//! xlsx 批量导入 / 导出。
//!
//! 列定义（第一行为表头，第二行起为数据）：
//! 组触发字符 | 组名称 | 组说明 | 组启用 | 条目名称 | 条目内容 | 条目备注 | 条目启用
//!
//! 导入按「组触发字符」聚合分组、按「条目名称」去重；导出生成与导入同构的表格，
//! 因此导出的文件可以直接改完再导回，往返不丢字段。

use std::collections::HashMap;
use std::io::Cursor;

use calamine::{open_workbook_auto_from_rs, Data, Reader};

use crate::model::{self, Group, GroupsFile, Item, ItemStats};

/// 导出表头，顺序即列顺序。
pub const HEADERS: [&str; 8] = [
    "组触发字符",
    "组名称",
    "组说明",
    "组启用",
    "条目名称",
    "条目内容",
    "条目备注",
    "条目启用",
];

/// 解析结果：待导入的组配置 + 逐行明细 + 逐行提示。
pub struct Parsed {
    /// 解析出的组配置（id、时间戳已补齐）。
    pub file: GroupsFile,
    /// 逐行明细，供导入预览表格展示。
    pub rows: Vec<RowInfo>,
    /// 被跳过或修正的行，返回给前端提示。
    pub warnings: Vec<String>,
}

/// 单行解析结果。
#[derive(Clone)]
pub struct RowInfo {
    /// Excel 中的行号（1 起，含表头）。
    pub line: usize,
    /// new / upd / conflict / invalid；upd 由命令层比对现有库后判定。
    pub status: String,
    pub trigger: String,
    pub group_name: String,
    pub label: String,
    pub content: String,
    pub enabled: bool,
    pub remark: String,
    /// 冲突或非法原因。
    pub message: String,
    /// 组触发字符/组名称是否留空沿用了上一行。
    pub inherited: bool,
}

/// 上一有效行携带的组信息，供后续行留空沿用。
#[derive(Clone)]
struct PrevGroup {
    trigger: String,
    name: String,
}

/// 列索引映射，按表头文字识别。
#[derive(Default)]
struct Cols {
    trigger: Option<usize>,
    group_name: Option<usize>,
    group_desc: Option<usize>,
    group_enabled: Option<usize>,
    label: Option<usize>,
    content: Option<usize>,
    remark: Option<usize>,
    item_enabled: Option<usize>,
}

/// 单元格转文本：数字去掉无意义小数，布尔转「是/否」。
fn cell_text(cell: Option<&Data>) -> String {
    match cell {
        Some(Data::String(s)) => s.clone(),
        Some(Data::Int(i)) => i.to_string(),
        Some(Data::Float(f)) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                f.to_string()
            }
        }
        Some(Data::Bool(b)) => if *b { "是".to_string() } else { "否".to_string() },
        Some(Data::DateTimeIso(s)) | Some(Data::DurationIso(s)) => s.clone(),
        _ => String::new(),
    }
}

/// 表头文字归一化：去空白、去必填星号、去括号说明。
fn normalize_header(raw: &str) -> String {
    let mut s = String::new();
    for ch in raw.chars() {
        match ch {
            '*' | '＊' | ' ' | '\u{3000}' | '(' | ')' | '（' | '）' => continue,
            _ => s.push(ch),
        }
    }
    s
}

/// 按表头文字判断该列含义。
fn classify(header: &str) -> Option<&'static str> {
    let h = normalize_header(header);
    if h.is_empty() {
        return None;
    }
    let has = |k: &str| h.contains(k);
    if has("触发") || has("前缀") {
        return Some("trigger");
    }
    if has("启用") || has("是否") {
        return if has("组") { Some("group_enabled") } else { Some("item_enabled") };
    }
    if has("备注") {
        return Some("remark");
    }
    if has("内容") || has("正文") || has("话术") {
        return Some("content");
    }
    if has("条目") {
        return Some("label");
    }
    if has("名称") && has("组") {
        return Some("group_name");
    }
    if has("名称") {
        return Some("label");
    }
    if has("说明") || has("描述") {
        return Some("group_desc");
    }
    None
}

/// 「是/否」类单元格解析，缺省视为启用。
fn parse_enabled(raw: &str) -> bool {
    let v = raw.trim().to_ascii_lowercase();
    if v.is_empty() {
        return true;
    }
    !matches!(v.as_str(), "否" | "no" | "n" | "0" | "false" | "关闭" | "停用" | "×" | "x")
}

fn now_stamp() -> String {
    chrono::Local::now().to_rfc3339()
}

fn opt_text(raw: String) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// 解析 xlsx 字节为组配置。
pub fn parse(bytes: &[u8]) -> Result<Parsed, String> {
    if bytes.is_empty() {
        return Err("文件内容为空".to_string());
    }
    let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec()))
        .map_err(|e| format!("无法读取 xlsx：{e}"))?;
    let range = workbook
        .worksheet_range_at(0)
        .ok_or_else(|| "文件里没有工作表".to_string())?
        .map_err(|e| format!("读取工作表失败：{e}"))?;

    let rows: Vec<&[Data]> = range.rows().collect();
    if rows.is_empty() {
        return Err("工作表是空的".to_string());
    }

    let mut cols = Cols::default();
    for (idx, cell) in rows[0].iter().enumerate() {
        let text = cell_text(Some(cell));
        match classify(&text) {
            Some("trigger") => cols.trigger.get_or_insert(idx),
            Some("group_name") => cols.group_name.get_or_insert(idx),
            Some("group_desc") => cols.group_desc.get_or_insert(idx),
            Some("group_enabled") => cols.group_enabled.get_or_insert(idx),
            Some("label") => cols.label.get_or_insert(idx),
            Some("content") => cols.content.get_or_insert(idx),
            Some("remark") => cols.remark.get_or_insert(idx),
            Some("item_enabled") => cols.item_enabled.get_or_insert(idx),
            _ => continue,
        };
    }
    if cols.trigger.is_none() {
        return Err(format!(
            "未识别到「组触发字符」列，表头需包含该列。当前表头：{}",
            rows[0]
                .iter()
                .map(|c| cell_text(Some(c)))
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }

    let pick = |row: &[Data], idx: Option<usize>| -> String {
        idx.and_then(|i| row.get(i))
            .map(|c| cell_text(Some(c)))
            .unwrap_or_default()
    };

    let mut groups: Vec<Group> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut infos: Vec<RowInfo> = Vec::new();
    // (触发字符, 条目名称) → 首次出现的 Excel 行号，用于识别同表重复。
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    // 上一有效行的组信息：组触发字符与组名称留空时沿用。
    let mut last: Option<PrevGroup> = None;

    for (offset, row) in rows.iter().enumerate().skip(1) {
        let row_no = offset + 1;
        if row.iter().all(|c| cell_text(Some(c)).trim().is_empty()) {
            continue;
        }

        let mut trigger = pick(row, cols.trigger).trim().to_ascii_lowercase();
        let mut group_name = pick(row, cols.group_name).trim().to_string();
        let label = pick(row, cols.label).trim().to_string();
        let content = pick(row, cols.content);
        let remark = pick(row, cols.remark).trim().to_string();
        let enabled = parse_enabled(&pick(row, cols.item_enabled));

        let mut info = RowInfo {
            line: row_no,
            status: "new".to_string(),
            trigger: trigger.clone(),
            group_name: group_name.clone(),
            label: label.clone(),
            content: content.clone(),
            enabled,
            remark: remark.clone(),
            message: String::new(),
            inherited: false,
        };

        if trigger.is_empty() {
            match last.as_ref() {
                Some(prev) => {
                    trigger = prev.trigger.clone();
                    if group_name.is_empty() {
                        group_name = prev.name.clone();
                    }
                    info.trigger = trigger.clone();
                    info.group_name = group_name.clone();
                    info.inherited = true;
                }
                None => {
                    info.status = "invalid".to_string();
                    info.message = "缺少组触发字符".to_string();
                    warnings.push(format!("第 {row_no} 行缺少组触发字符，已跳过"));
                    infos.push(info);
                    continue;
                }
            }
        }
        if let Err(err) = model::validate_trigger(&trigger) {
            info.status = "invalid".to_string();
            info.message = format!("触发字符不合法：{err}");
            warnings.push(format!("第 {row_no} 行触发字符「{trigger}」不合法：{err}，已跳过"));
            infos.push(info);
            continue;
        }

        let group_desc = opt_text(pick(row, cols.group_desc));
        let group_enabled = parse_enabled(&pick(row, cols.group_enabled));

        let group_index = match groups.iter().position(|g| g.trigger == trigger) {
            Some(i) => {
                let g = &mut groups[i];
                if !group_name.is_empty() {
                    g.name = group_name;
                }
                if group_desc.is_some() {
                    g.description = group_desc;
                }
                g.enabled = group_enabled;
                i
            }
            None => {
                let stamp = now_stamp();
                groups.push(Group {
                    id: uuid::Uuid::new_v4().to_string(),
                    trigger: trigger.clone(),
                    name: group_name,
                    description: group_desc,
                    enabled: group_enabled,
                    order: groups.len() as i64,
                    created_at: stamp.clone(),
                    updated_at: stamp,
                    items: Vec::new(),
                });
                groups.len() - 1
            }
        };

        // 记录本行组信息，供后续留空单元格沿用（组信息行同样可作为沿用来源）。
        last = Some(PrevGroup {
            trigger: trigger.clone(),
            name: groups[group_index].name.clone(),
        });

        if label.is_empty() {
            // 只有组信息的行：允许，用于新建空组或只改组设置，不计入条目明细。
            continue;
        }

        let stamp = now_stamp();
        let item = Item {
            id: uuid::Uuid::new_v4().to_string(),
            label: label.clone(),
            content,
            remark: opt_text(remark),
            enabled,
            order: groups[group_index].items.len() as i64,
            hotkey_hint: None,
            completion: false,
            created_at: stamp.clone(),
            updated_at: stamp,
            stats: ItemStats::default(),
        };
        if let Err(err) = model::validate_item(&item) {
            info.status = "invalid".to_string();
            info.message = format!("条目不合法：{err}");
            warnings.push(format!("第 {row_no} 行条目「{}」不合法：{err}，已跳过", item.label));
            infos.push(info);
            continue;
        }

        let key = (trigger.clone(), label.clone());
        match seen.get(&key).copied() {
            Some(first) => {
                info.status = "conflict".to_string();
                info.message = format!("与本表第 {first} 行重复，已按本行覆盖");
                warnings.push(format!("第 {row_no} 行条目「{label}」与第 {first} 行重复，已用后者覆盖"));
            }
            None => {
                seen.insert(key, row_no);
            }
        }

        let target = &mut groups[group_index];
        match target.items.iter_mut().find(|i| i.label == item.label) {
            Some(existing) => {
                let keep_id = existing.id.clone();
                *existing = item;
                // 同表内重复条目：保留既有 id，避免前端引用失效。
                existing.id = keep_id;
            }
            None => target.items.push(item),
        }

        infos.push(info);
    }

    if groups.is_empty() {
        return Err("没有解析到任何有效数据行（需包含「组触发字符」和「条目名称」）".to_string());
    }

    for g in &mut groups {
        if g.name.is_empty() {
            g.name = g.trigger.clone();
        }
    }

    // 提示过多时截断，避免前端提示条过载。
    if warnings.len() > 20 {
        let more = warnings.len() - 20;
        warnings.truncate(20);
        warnings.push(format!("另有 {more} 条提示已省略"));
    }

    Ok(Parsed {
        file: GroupsFile {
            schema_version: model::SCHEMA_VERSION,
            revision: 0,
            groups,
        },
        rows: infos,
        warnings,
    })
}

/// 把组配置写成 xlsx 字节。
pub fn build(file: &GroupsFile) -> Result<Vec<u8>, String> {
    use rust_xlsxwriter::Workbook;

    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name("短语库").map_err(|e| format!("创建工作表失败：{e}"))?;

    for (col, head) in HEADERS.iter().enumerate() {
        sheet
            .write_string(0, col as u16, *head)
            .map_err(|e| format!("写入表头失败：{e}"))?;
    }
    let widths = [14.0_f64, 18.0, 24.0, 8.0, 20.0, 56.0, 22.0, 8.0];
    for (col, w) in widths.iter().enumerate() {
        let _ = sheet.set_column_width(col as u16, *w);
    }

    let yes_no = |v: bool| if v { "是" } else { "否" };
    let mut row: u32 = 1;
    for group in &file.groups {
        let mut wrote_any = false;
        for item in &group.items {
            sheet
                .write_string(row, 0, group.trigger.as_str())
                .map_err(|e| format!("写入失败（第 {} 行）：{e}", row + 1))?;
            sheet.write_string(row, 1, group.name.as_str()).map_err(|e| e.to_string())?;
            sheet
                .write_string(row, 2, group.description.clone().unwrap_or_default().as_str())
                .map_err(|e| e.to_string())?;
            sheet.write_string(row, 3, yes_no(group.enabled)).map_err(|e| e.to_string())?;
            sheet.write_string(row, 4, item.label.as_str()).map_err(|e| e.to_string())?;
            sheet.write_string(row, 5, item.content.as_str()).map_err(|e| e.to_string())?;
            sheet
                .write_string(row, 6, item.remark.clone().unwrap_or_default().as_str())
                .map_err(|e| e.to_string())?;
            sheet.write_string(row, 7, yes_no(item.enabled)).map_err(|e| e.to_string())?;
            row += 1;
            wrote_any = true;
        }
        if !wrote_any {
            // 空组也导出一行组信息，导回时据此还原空组。
            sheet.write_string(row, 0, group.trigger.as_str()).map_err(|e| e.to_string())?;
            sheet.write_string(row, 1, group.name.as_str()).map_err(|e| e.to_string())?;
            sheet
                .write_string(row, 2, group.description.clone().unwrap_or_default().as_str())
                .map_err(|e| e.to_string())?;
            sheet.write_string(row, 3, yes_no(group.enabled)).map_err(|e| e.to_string())?;
            row += 1;
        }
    }

    workbook
        .save_to_buffer()
        .map_err(|e| format!("生成 xlsx 失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_headers() {
        assert_eq!(classify("组触发字符"), Some("trigger"));
        assert_eq!(classify("*组名称"), Some("group_name"));
        assert_eq!(classify("组启用"), Some("group_enabled"));
        assert_eq!(classify("条目名称"), Some("label"));
        assert_eq!(classify("条目内容"), Some("content"));
        assert_eq!(classify("条目备注"), Some("remark"));
        assert_eq!(classify("条目启用"), Some("item_enabled"));
        assert_eq!(classify("随便一列"), None);
    }

    #[test]
    fn roundtrip_build_then_parse() {
        let file = GroupsFile {
            schema_version: model::SCHEMA_VERSION,
            revision: 0,
            groups: vec![Group {
                id: "g1".into(),
                trigger: "wk".into(),
                name: "问候".into(),
                description: Some("日常用语".into()),
                enabled: true,
                order: 0,
                created_at: String::new(),
                updated_at: String::new(),
                items: vec![Item {
                    id: "i1".into(),
                    label: "打招呼".into(),
                    content: "您好，请问有什么可以帮您？".into(),
                    remark: Some("前台常用".into()),
                    enabled: true,
                    order: 0,
                    hotkey_hint: None,
                    completion: false,
                    created_at: String::new(),
                    updated_at: String::new(),
                    stats: ItemStats::default(),
                }],
            }],
        };
        let bytes = build(&file).expect("build");
        let parsed = parse(&bytes).expect("parse");
        assert_eq!(parsed.file.groups.len(), 1);
        assert_eq!(parsed.file.groups[0].trigger, "wk");
        assert_eq!(parsed.file.groups[0].items.len(), 1);
        assert_eq!(parsed.file.groups[0].items[0].label, "打招呼");
        assert_eq!(parsed.file.groups[0].items[0].content, "您好，请问有什么可以帮您？");
        assert!(parsed.warnings.is_empty());
    }
}
