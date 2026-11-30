//! 配置与数据持久化
//!
//! - 数据目录：`%APPDATA%\Quickuuu\`
//! - 写入策略：临时文件 + 原子重命名；写前备份，保留最近 3 份
//! - 编码：UTF-8 无 BOM，缩进 2 空格

use crate::model::{demo_groups, GroupsFile, Settings, SCHEMA_VERSION};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 备份保留数量。
pub const BACKUP_KEEP: usize = 3;

/// 数据目录：`%APPDATA%\Quickuuu`；无法获取时退化为程序当前目录下的 data。
pub fn data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("Quickuuu");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
}

pub fn groups_path() -> PathBuf {
    data_dir().join("groups.json")
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn backups_dir() -> PathBuf {
    data_dir().join("backups")
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// 确保数据目录存在。
pub fn ensure_dirs() -> std::io::Result<()> {
    fs::create_dir_all(data_dir())?;
    fs::create_dir_all(backups_dir())?;
    fs::create_dir_all(logs_dir())?;
    Ok(())
}

/// 原子写入：先写 `.tmp` 再重命名覆盖目标。
pub fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }
    // Windows 上 rename 目标已存在时会失败，先移除旧文件。
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// 备份指定文件到 backups 目录，返回备份文件路径。
pub fn backup_file(path: &Path, prefix: &str) -> std::io::Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    fs::create_dir_all(backups_dir())?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let target = backups_dir().join(format!("{}.{}.json", prefix, stamp));
    fs::copy(path, &target)?;
    prune_backups(prefix)?;
    Ok(Some(target))
}

/// 仅保留最近 `keep` 份备份。
pub fn prune_backups(prefix: &str) -> std::io::Result<()> {
    let dir = backups_dir();
    if !dir.exists() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(prefix) && n.ends_with(".json"))
                .unwrap_or(false)
        })
        .collect();
    entries.sort();
    while entries.len() > BACKUP_KEEP {
        let oldest = entries.remove(0);
        let _ = fs::remove_file(oldest);
    }
    Ok(())
}

/// 读取 JSON 文件为字符串；不存在返回 None。
pub fn read_json_string(path: &Path) -> std::io::Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(path)?;
    let text = String::from_utf8(raw)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(text.trim_start_matches('\u{feff}').to_string()))
}

/// 加载短语组；文件不存在或损坏时返回默认值，并尝试回退最近备份。
pub fn load_groups() -> (GroupsFile, Option<String>) {
    let path = groups_path();
    match read_json_string(&path) {
        Ok(Some(text)) => match serde_json::from_str::<GroupsFile>(&text) {
            Ok(groups) => {
                // 语义校验失败（如重复触发字符）同样回退备份，避免带病数据进入运行态。
                if let Err(e) = crate::model::validate_groups(&groups) {
                    let warning = format!("groups.json 校验失败（{e}），已回退最近备份");
                    if let Some(fallback) = load_latest_backup("groups") {
                        if let Ok(groups) = serde_json::from_str::<GroupsFile>(&fallback) {
                            if crate::model::validate_groups(&groups).is_ok() {
                                return (groups, Some(warning));
                            }
                        }
                    }
                    return (GroupsFile::default(), Some(warning));
                }
                let (mut groups, migrated) = migrate_groups(groups);
                if let Some(warning) = migrated {
                    // 迁移结果立即回写：save_groups 内部会先备份旧文件。
                    if let Err(e) = save_groups(&mut groups) {
                        return (
                            groups,
                            Some(format!("{warning}；迁移结果写回失败：{e}")),
                        );
                    }
                    return (groups, Some(warning));
                }
                (groups, None)
            }
            Err(e) => {
                let warning = format!("groups.json 解析失败（{}），已回退默认数据", e);
                if let Some(fallback) = load_latest_backup("groups") {
                    if let Ok(groups) = serde_json::from_str::<GroupsFile>(&fallback) {
                        return (groups, Some(warning));
                    }
                }
                (GroupsFile::default(), Some(warning))
            }
        },
        // 首次启动、本地无 groups.json：写入内置示例组，保证拿到程序即可直接体验。
        Ok(None) => {
            let mut groups = demo_groups();
            match save_groups(&mut groups) {
                Ok(_) => (
                    groups,
                    Some("首次启动，已生成示例短语组，可直接体验或替换为自有内容".to_string()),
                ),
                Err(e) => (groups, Some(format!("示例短语组初始化失败：{e}"))),
            }
        },
        Err(e) => (
            GroupsFile::default(),
            Some(format!("读取 groups.json 失败：{}", e)),
        ),
    }
}

/// 加载配置。
pub fn load_settings() -> (Settings, Option<String>) {
    let path = settings_path();
    match read_json_string(&path) {
        Ok(Some(text)) => match serde_json::from_str::<Settings>(&text) {
            Ok(settings) => (settings, None),
            Err(e) => (
                Settings::default(),
                Some(format!("settings.json 解析失败（{}），已回退默认配置", e)),
            ),
        },
        // 首次启动、本地无 settings.json：写入默认配置，避免长期以空壳状态运行。
        Ok(None) => {
            let settings = Settings::default();
            match save_settings(&settings) {
                Ok(_) => (settings, None),
                Err(e) => (settings, Some(format!("默认配置初始化失败：{e}"))),
            }
        },
        Err(e) => (
            Settings::default(),
            Some(format!("读取 settings.json 失败：{}", e)),
        ),
    }
}

/// 按 schema_version 迁移短语组数据。
///
/// 返回 `(迁移后的数据, 可选提示)`：
/// - 版本一致：原样返回，无提示；
/// - 版本较低：逐级迁移到当前版本，返回迁移提示；
/// - 版本更高（降级场景）：回退默认数据并给出提示，避免结构不兼容导致崩溃。
pub fn migrate_groups(mut groups: GroupsFile) -> (GroupsFile, Option<String>) {
    let from = groups.schema_version;
    if from == SCHEMA_VERSION {
        return (groups, None);
    }

    if from > SCHEMA_VERSION {
        return (
            GroupsFile::default(),
            Some(format!(
                "groups.json 版本 v{from} 高于程序支持的 v{SCHEMA_VERSION}，已回退默认数据"
            )),
        );
    }

    let mut current = from.max(0);
    while current < SCHEMA_VERSION {
        // 逐级迁移：v(n) -> v(n+1)。
        // 目前仅 v1 为基线版本，后续新增版本时在此追加分支。
        match current {
            0 => {
                // v0（无 schema_version 的历史文件）按 v1 结构处理。
                if groups.schema_version <= 0 {
                    groups.schema_version = 1;
                }
            }
            _ => {}
        }
        current += 1;
    }
    groups.schema_version = SCHEMA_VERSION;
    (
        groups,
        Some(format!("groups.json 已从 v{from} 迁移到 v{SCHEMA_VERSION}")),
    )
}

fn load_latest_backup(prefix: &str) -> Option<String> {
    let dir = backups_dir();
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(prefix) && n.ends_with(".json"))
                .unwrap_or(false)
        })
        .collect();
    entries.sort();
    let latest = entries.pop()?;
    read_json_string(&latest).ok().flatten()
}

/// 保存短语组（写前备份 + revision 自增 + 原子写入）。
pub fn save_groups(groups: &mut GroupsFile) -> std::io::Result<PathBuf> {
    ensure_dirs()?;
    let path = groups_path();
    let _ = backup_file(&path, "groups");
    groups.revision += 1;
    let text = serde_json::to_string_pretty(groups)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_atomic(&path, &text)?;
    Ok(path)
}

/// 保存配置。
pub fn save_settings(settings: &Settings) -> std::io::Result<PathBuf> {
    ensure_dirs()?;
    let path = settings_path();
    let _ = backup_file(&path, "settings");
    let text = serde_json::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_atomic(&path, &text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    /// APPDATA 是进程级环境变量，涉及它的测试必须串行执行。
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "quickuuu-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_write_and_read_back() {
        let dir = temp_dir("atomic");
        let path = dir.join("a.json");
        write_atomic(&path, r#"{"k":1}"#).unwrap();
        let text = read_json_string(&path).unwrap().unwrap();
        assert_eq!(text, r#"{"k":1}"#);
        // 覆盖写
        write_atomic(&path, r#"{"k":2}"#).unwrap();
        assert_eq!(read_json_string(&path).unwrap().unwrap(), r#"{"k":2}"#);
        let _ = fs::remove_dir_all(dir);
    }

    /// 首次启动（无 groups.json）应生成内置示例组并落盘，二次加载不再重复生成。
    #[test]
    fn first_launch_seeds_demo_groups() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_dir("seed-groups");
        let prev = std::env::var("APPDATA").ok();
        std::env::set_var("APPDATA", &dir);

        let (groups, warning) = load_groups();
        assert!(warning.is_some(), "首次初始化应给出提示");
        assert_eq!(groups.groups.len(), 5, "示例组数量应为 5");
        assert!(groups_path().exists(), "groups.json 应被写入");

        // 落盘内容必须能重新解析并通过完整校验
        let text = read_json_string(&groups_path()).unwrap().unwrap();
        let reloaded: GroupsFile = serde_json::from_str(&text).unwrap();
        assert!(crate::model::validate_groups(&reloaded).is_ok());
        assert_eq!(reloaded.groups.len(), 5);
        assert_eq!(reloaded.revision, groups.revision);

        // 内容不得含真实业务关键词（脱敏底线）
        for kw in ["影城", "万达", "陕西", "甘肃", "青海", "宁夏", "新疆"] {
            assert!(!text.contains(kw), "示例数据不应包含业务词：{}", kw);
        }

        // 已存在配置时不再生成，提示为空
        let (again, warning2) = load_groups();
        assert!(warning2.is_none());
        assert_eq!(again.groups.len(), 5);

        match prev {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// 首次启动（无 settings.json）应写入默认配置。
    #[test]
    fn first_launch_writes_default_settings() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_dir("seed-settings");
        let prev = std::env::var("APPDATA").ok();
        std::env::set_var("APPDATA", &dir);

        let (settings, warning) = load_settings();
        assert!(warning.is_none());
        assert!(settings_path().exists(), "settings.json 应被写入");
        assert_eq!(settings.trigger.prefix_char, Settings::default().trigger.prefix_char);

        match prev {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn read_missing_file_returns_none() {
        let dir = temp_dir("missing");
        assert!(read_json_string(&dir.join("none.json")).unwrap().is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bom_is_stripped() {
        let dir = temp_dir("bom");
        let path = dir.join("bom.json");
        fs::write(&path, "\u{feff}{\"a\":1}").unwrap();
        let text = read_json_string(&path).unwrap().unwrap();
        assert!(text.starts_with('{'));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_same_version_is_noop() {
        let file = GroupsFile {
            schema_version: crate::model::SCHEMA_VERSION,
            revision: 7,
            ..Default::default()
        };
        let (out, msg) = super::migrate_groups(file);
        assert!(msg.is_none());
        assert_eq!(out.revision, 7);
        assert_eq!(out.schema_version, crate::model::SCHEMA_VERSION);
    }

    #[test]
    fn migrate_legacy_version_upgrades() {
        let file = GroupsFile {
            schema_version: 0,
            ..Default::default()
        };
        let (out, msg) = super::migrate_groups(file);
        assert_eq!(out.schema_version, crate::model::SCHEMA_VERSION);
        let msg = msg.unwrap_or_default();
        assert!(msg.contains("迁移"), "unexpected message: {msg}");
    }

    #[test]
    fn migrate_future_version_falls_back() {
        let file = GroupsFile {
            schema_version: crate::model::SCHEMA_VERSION + 1,
            ..Default::default()
        };
        let (out, msg) = super::migrate_groups(file);
        assert_eq!(out.schema_version, crate::model::SCHEMA_VERSION);
        assert!(out.groups.is_empty());
        let msg = msg.unwrap_or_default();
        assert!(msg.contains("高于"), "unexpected message: {msg}");
    }
}
