//! 动态变量求值（纯逻辑，不依赖 Win32，便于单元测试）
//!
//! 变量语法：`{名称}`，名称不区分大小写；`{{` / `}}` 表示字面花括号。
//! 求值顺序：从左到右单次扫描；遇到 `{input:提示}` 时中断并返回待输入请求。

use chrono::{DateTime, Datelike, FixedOffset, Local};
use std::collections::VecDeque;

/// 求值上下文。
#[derive(Debug, Clone)]
pub struct VariableContext {
    /// 当前时间（带时区），由调用方注入以便测试。
    pub now: DateTime<FixedOffset>,
    /// UUID 覆盖值（测试用）；None 时随机生成。
    pub uuid_override: Option<String>,
}

impl VariableContext {
    /// 使用本机当前时间构造上下文。
    pub fn now_local() -> Self {
        let local = Local::now();
        Self {
            now: local.fixed_offset(),
            uuid_override: None,
        }
    }
}

/// 待用户输入的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputRequest {
    /// 提示文字。
    pub prompt: String,
    /// 已经求值完成的前缀。
    pub resolved_prefix: String,
    /// 尚未求值的模板剩余部分。
    pub remaining_template: String,
}

/// 求值结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveResult {
    /// 已求值文本（遇到 input 时为前缀部分）。
    pub text: String,
    /// 需要用户输入的请求；None 表示求值完成。
    pub pending_input: Option<InputRequest>,
    /// 警告信息（未知变量、未闭合花括号等），用于日志。
    pub warnings: Vec<String>,
}

impl ResolveResult {
    pub fn is_complete(&self) -> bool {
        self.pending_input.is_none()
    }
}

/// 求值模板。
pub fn resolve(template: &str, ctx: &VariableContext) -> ResolveResult {
    resolve_with_inputs(template, ctx, &mut VecDeque::new())
}

/// 求值模板，允许预置 input 变量的回答。
pub fn resolve_with_inputs(
    template: &str,
    ctx: &VariableContext,
    inputs: &mut VecDeque<String>,
) -> ResolveResult {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];

        if ch == '{' {
            // 字面左花括号
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                out.push('{');
                i += 2;
                continue;
            }
            // 查找闭合花括号
            let mut j = i + 1;
            let mut closed = false;
            while j < chars.len() {
                if chars[j] == '}' {
                    closed = true;
                    break;
                }
                j += 1;
            }
            if !closed {
                warnings.push(format!(
                    "未闭合的变量花括号：位置 {}", i
                ));
                out.push('{');
                i += 1;
                continue;
            }

            let name: String = chars[i + 1..j].iter().collect();
            let trimmed = name.trim();

            if is_input_variable(trimmed) {
                let prompt = input_prompt(trimmed);
                if let Some(value) = inputs.pop_front() {
                    out.push_str(&value);
                    i = j + 1;
                    continue;
                }
                let remaining: String = chars[j + 1..].iter().collect();
                return ResolveResult {
                    text: out.clone(),
                    pending_input: Some(InputRequest {
                        prompt,
                        resolved_prefix: out,
                        remaining_template: remaining,
                    }),
                    warnings,
                };
            }

            match lookup_variable(trimmed, ctx) {
                Some(value) => out.push_str(&value),
                None => {
                    warnings.push(format!("未知变量：{{{}}}", trimmed));
                    // 保留原样
                    out.push('{');
                    out.push_str(&name);
                    out.push('}');
                }
            }
            i = j + 1;
            continue;
        }

        if ch == '}' {
            if i + 1 < chars.len() && chars[i + 1] == '}' {
                out.push('}');
                i += 2;
                continue;
            }
            out.push('}');
            i += 1;
            continue;
        }

        out.push(ch);
        i += 1;
    }

    ResolveResult {
        text: out,
        pending_input: None,
        warnings,
    }
}

fn is_input_variable(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("input:")
}

fn input_prompt(name: &str) -> String {
    // "input:提示文字" → "提示文字"（兼容全角冒号）
    let body = name
        .strip_prefix("input:")
        .or_else(|| name.strip_prefix("INPUT:"))
        .unwrap_or(name);
    let body = body.trim_start_matches(|c| c == ':' || c == '：');
    if body.trim().is_empty() {
        "请输入".to_string()
    } else {
        body.trim().to_string()
    }
}

fn lookup_variable(name: &str, ctx: &VariableContext) -> Option<String> {
    let key = name.to_lowercase();
    let now = &ctx.now;
    let value = match key.as_str() {
        "date" => now.format("%Y-%m-%d").to_string(),
        "date_cn" => format!(
            "{}年{:02}月{:02}日",
            now.year(),
            now.month(),
            now.day()
        ),
        "time" => now.format("%H:%M:%S").to_string(),
        "time_short" => now.format("%H:%M").to_string(),
        "datetime" => now.format("%Y-%m-%d %H:%M:%S").to_string(),
        "year" => format!("{}", now.year()),
        "month" => format!("{}", now.month()),
        "weekday" => weekday_cn(now.weekday().num_days_from_monday()),
        "newline" => "\n".to_string(),
        "uuid" => ctx
            .uuid_override
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        // 光标位置变量需要 Win32 支持，当前版本不实现，保留原样。
        _ => return None,
    };
    Some(value)
}

fn weekday_cn(days_from_monday: u32) -> String {
    const WEEKDAYS: [&str; 7] = [
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
        "星期日",
    ];
    WEEKDAYS
        .get(days_from_monday as usize)
        .copied()
        .unwrap_or("星期一")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ctx() -> VariableContext {
        let offset = FixedOffset::east_opt(8 * 3600).unwrap();
        VariableContext {
            now: offset
                .with_ymd_and_hms(2026, 11, 28, 9, 5, 7)
                .single()
                .expect("构造固定时间"),
            uuid_override: None,
        }
    }

    #[test]
    fn basic_date_and_time() {
        let r = resolve("{date} {time}", &ctx());
        assert_eq!(r.text, "2026-11-28 09:05:07");
        assert!(r.is_complete());
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn chinese_date_and_weekday() {
        let r = resolve("{date_cn} {weekday}", &ctx());
        assert_eq!(r.text, "2026年11月28日 星期六");
    }

    #[test]
    fn date_time_short_and_parts() {
        let r = resolve("{datetime}|{time_short}|{year}|{month}", &ctx());
        assert_eq!(r.text, "2026-11-28 09:05:07|09:05|2026|11");
    }

    #[test]
    fn variable_names_are_case_insensitive() {
        let r = resolve("{DATE}-{Time_Short}", &ctx());
        assert_eq!(r.text, "2026-11-28-09:05");
    }

    #[test]
    fn escaped_braces_are_literal() {
        let r = resolve("{{date}} 是字面量", &ctx());
        assert_eq!(r.text, "{date} 是字面量");
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn unknown_variable_kept_as_is() {
        let r = resolve("值：{unknown_var}", &ctx());
        assert_eq!(r.text, "值：{unknown_var}");
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].contains("unknown_var"));
    }

    #[test]
    fn unclosed_brace_kept() {
        let r = resolve("前缀 {date", &ctx());
        assert_eq!(r.text, "前缀 {date");
        assert_eq!(r.warnings.len(), 1);
    }

    #[test]
    fn clipboard_variable_is_not_supported() {
        // 本工具不涉及剪贴板：{clipboard} 视为未知变量，原文保留并给出警告。
        let r = resolve("[{clipboard}]", &ctx());
        assert_eq!(r.text, "[{clipboard}]");
        assert!(!r.warnings.is_empty());
    }

    #[test]
    fn input_variable_breaks_evaluation() {
        let r = resolve("您好，{input:请输入姓名}，欢迎", &ctx());
        assert_eq!(r.text, "您好，");
        let pending = r.pending_input.as_ref().expect("应返回待输入请求");
        assert_eq!(pending.prompt, "请输入姓名");
        assert_eq!(pending.remaining_template, "，欢迎");
        assert!(!r.is_complete());
    }

    #[test]
    fn input_variable_resolved_with_provided_value() {
        let mut inputs = VecDeque::new();
        inputs.push_back("张三".to_string());
        let r = resolve_with_inputs("您好，{input:请输入姓名}，欢迎", &ctx(), &mut inputs);
        assert_eq!(r.text, "您好，张三，欢迎");
        assert!(r.is_complete());
    }

    #[test]
    fn input_only_one_per_template_supported() {
        let mut inputs = VecDeque::new();
        inputs.push_back("A".to_string());
        let r = resolve_with_inputs("{input:第一个}-{input:第二个}", &ctx(), &mut inputs);
        // 第二次 input 无预置值 → 再次返回待输入
        assert_eq!(r.text, "A-");
        assert_eq!(r.pending_input.unwrap().prompt, "第二个");
    }

    #[test]
    fn newline_variable() {
        let r = resolve("第一行{newline}第二行", &ctx());
        assert_eq!(r.text, "第一行\n第二行");
    }

    #[test]
    fn uuid_variable_format() {
        let r = resolve("{uuid}", &ctx());
        assert_eq!(r.text.len(), 36);
        assert_eq!(r.text.matches('-').count(), 4);
    }

    #[test]
    fn multiple_variables_in_one_template() {
        let r = resolve("{year}/{month}/{date}-{time_short}", &ctx());
        assert_eq!(r.text, "2026/11/2026-11-28-09:05");
    }

    #[test]
    fn no_variable_template_unchanged() {
        let text = "普通文本，无变量";
        assert_eq!(resolve(text, &ctx()).text, text);
    }
}
