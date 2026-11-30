//! Quickuuu 核心模块。
//!
//! 模块依赖方向（禁止反向）：
//! hook / menu / storage → matcher / inject / variable → model
//! state 汇总运行时状态，供命令层读取。
pub mod hook;
pub mod inject;
pub mod matcher;
pub mod menu;
pub mod model;
pub mod single_instance;
pub mod state;
pub mod storage;
pub mod variable;
pub mod window;
pub mod xlsx;

use crossbeam_channel::Receiver;
use hook::HookEvent;
use matcher::{KeyEvent, Outcome, Phase};
use model::{Group, GroupsFile, Item, Settings};
use state::{RuntimeState, StateSnapshot};
use tauri::{AppHandle, Emitter};

/// 运行状态变化事件。
pub const EVENT_STATE: &str = "quickuuu://state";
/// 注入结果事件。
pub const EVENT_INJECTED: &str = "quickuuu://injected";

/// 运行日志：追加写入数据目录下 `logs/quickuuu-YYYY-MM-DD.log`。
///
/// 应用以 windows 子系统启动，没有控制台，日志必须落盘才能保留排查能力；
/// 写盘失败时静默降级，不影响主流程。
pub(crate) fn log(message: &str) {
    use std::io::Write as _;

    let now = chrono::Local::now();
    let line = format!("[{}] {}\n", now.format("%Y-%m-%d %H:%M:%S%.3f"), message);
    // 从命令行（cargo run 保留控制台）启动时仍能看到输出，GUI 启动时输出被系统丢弃。
    eprint!("{}", line);

    let dir = storage::logs_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("quickuuu-{}.log", now.format("%Y-%m-%d")));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

/// 读取配置并初始化全局状态。
fn bootstrap() -> Vec<String> {
    let mut warnings = Vec::new();
    if let Err(e) = storage::ensure_dirs() {
        warnings.push(format!("创建数据目录失败：{}", e));
    }
    let (groups, warn_groups) = storage::load_groups();
    let (settings, warn_settings) = storage::load_settings();
    warnings.extend(warn_groups);
    warnings.extend(warn_settings);
    warnings.extend(groups_warnings(&groups));
    state::init(groups, settings);

    // 菜单宽度一次性迁移：旧版本默认值 360 与实际弹窗对齐预览页后的 330 不一致，
    // 仅在仍为旧默认值 360 时改写一次并落盘，用户自定义过的宽度保持原样。
    let legacy_width = 360u32;
    let new_width = crate::menu::MENU_WIDTH as u32;
    let migrated = state::with_state(|st| {
        if st.settings.appearance.menu_width == legacy_width && legacy_width != new_width {
            st.settings.appearance.menu_width = new_width;
            Some(st.settings.clone())
        } else {
            None
        }
    })
    .flatten();
    if let Some(snap) = migrated {
        match storage::save_settings(&snap) {
            Ok(_) => log(&format!("菜单宽度已迁移：{legacy_width} -> {new_width}")),
            Err(e) => warnings.push(format!("菜单宽度迁移写盘失败：{}", e)),
        }
    }

    warnings
}

fn groups_warnings(groups: &GroupsFile) -> Vec<String> {
    match model::validate_groups(groups) {
        Ok(()) => Vec::new(),
        Err(e) => vec![format!("配置库校验未通过：{}", e)],
    }
}

/// 启动钩子并派发匹配线程。
pub fn start_hook(app: AppHandle) -> Result<(), String> {
    if hook::state() == hook::HookState::Running {
        return Ok(());
    }
    let rx = hook::start()?;
    state::with_state(|s| s.hooked = true);
    spawn_matcher(app, rx);
    log("全局键盘钩子已安装");
    Ok(())
}

/// 停止钩子。
pub fn stop_hook() {
    hook::stop();
    state::with_state(|s| {
        s.hooked = false;
        s.matcher.finish_inject();
    });
    log("全局键盘钩子已卸载");
}

fn spawn_matcher(app: AppHandle, rx: Receiver<HookEvent>) {
    let spawned = std::thread::Builder::new()
        .name("quickuuu-matcher".to_string())
        .spawn(move || {
            while let Ok(event) = rx.recv() {
                match event {
                    HookEvent::MouseClick { x, y, .. } => {
                        // 点在菜单窗口范围内的点击必须交给菜单处理。
                        // 这里若照旧当作点了别处而先取消并隐藏，前端 click
                        // 回调到达时流程已回到 Idle，表现为点击条目没反应。
                        if menu::contains_point(&app, x, y) {
                            continue;
                        }
                        let snapshot = state::with_state(|s| {
                            let _ = s.matcher.on_mouse_click();
                            let hooked = s.hooked;
                            StateSnapshot::from_state(&*s, hooked)
                        });
                        if let Some(snapshot) = snapshot {
                            menu::hide(&app);
                            let _ = app.emit(EVENT_STATE, &snapshot);
                        }
                    }
                    HookEvent::Key { .. } => {
                        if let Some(key) = hook::to_key_event(&event) {
                            handle_key(&app, key);
                        }
                    }
                }
            }
            log("匹配线程已启动");
        });
    if let Err(e) = spawned {
        log(&format!("匹配线程创建失败：{}", e));
    }
}

fn handle_key(app: &AppHandle, key: KeyEvent) {
    let foreground = window::foreground();

    let computed = state::with_state(|s| {
        // 仅在空闲态做作用域判定，避免打断进行中的输入流程。
        if s.matcher.phase() == Phase::Idle {
            if let Some(fg) = &foreground {
                let mode = window::ScopeMode::from(s.settings.scope.mode);
                if !window::is_scope_allowed(
                    mode,
                    &s.settings.scope.process_list,
                    &fg.process_name,
                    false,
                ) {
                    return None;
                }
            }
        }

        // 记录喂入本按键前的菜单状态：方向键移动高亮不会再产出 MenuOpen，
        // 此时候选集合并没有变化，重复 show() 会把窗口整表重建并重置滚动位置。
        let menu_was_open = s.matcher.phase() == Phase::MenuOpen;
        let outcome = {
            let RuntimeState { groups, matcher, .. } = &mut *s;
            matcher.feed(&key, &groups.groups)
        };

        if matches!(outcome, Outcome::Armed { .. }) {
            s.armed_hwnd = foreground.as_ref().map(|f| f.hwnd).unwrap_or(0);
        }

        let snapshot = StateSnapshot::from_state(&*s, s.hooked);
        let settings = s.settings.clone();
        let armed_hwnd = s.armed_hwnd;
        let selected = s.matcher.selected();
        let menu_open = s.matcher.phase() == Phase::MenuOpen;
        Some((outcome, snapshot, settings, armed_hwnd, selected, menu_open, menu_was_open))
    })
    .flatten();

    let Some((outcome, snapshot, settings, armed_hwnd, selected, menu_open, menu_was_open)) = computed else {
        return;
    };

    match outcome {
        Outcome::MenuOpen { candidates, .. } => {
            // 菜单期任何一次结果（弹出、方向键移动、过滤）都算用户活动，重置空闲超时。
            menu::touch();
            // 菜单已打开时（方向键移动高亮），候选列表未变，仅需同步高亮；
            // 不再重建窗口内容，否则高亮行会被重新渲染并重置回第一项。
            if !menu_was_open {
                if let Err(e) = menu::show(app, &candidates, &settings.appearance, settings.behavior.menu_max_items, settings.behavior.menu_timeout_ms) {
                    log(&format!("菜单显示失败：{}", e));
                }
            }
            // 窗口尺寸与高亮二次同步下发，保证条数与选中项实时一致。
            if let Err(e) = menu::sync_selection(app, candidates.len(), selected, &settings.appearance, settings.behavior.menu_max_items) {
                log(&format!("菜单高亮同步失败：{}", e));
            }
        }
        Outcome::Selecting { candidates, .. } => {
            // 过滤字符、退格同样属于用户活动，会把空闲超时推后。
            menu::touch();
            // 菜单已打开时同步过滤结果；候选为空且菜单未打开则无需隐藏。
            if menu_open {
                if let Err(e) = menu::show(app, &candidates, &settings.appearance, settings.behavior.menu_max_items, settings.behavior.menu_timeout_ms) {
                    log(&format!("菜单刷新失败：{}", e));
                } else if let Err(e) = menu::sync_selection(app, candidates.len(), selected, &settings.appearance, settings.behavior.menu_max_items) {
                    log(&format!("菜单高亮同步失败：{}", e));
                }
            } else {
                menu::hide(app);
            }
        }
        Outcome::DirectInject { plan } => {
            menu::hide(app);
            spawn_inject(app.clone(), plan, settings, armed_hwnd);
        }
        Outcome::Cancelled { .. } => {
            menu::hide(app);
        }
        Outcome::Armed { .. } | Outcome::Ignored => {}
    }

    let _ = app.emit(EVENT_STATE, &snapshot);
}

/// 在独立线程执行变量求值与注入，避免阻塞匹配线程。
fn spawn_inject(app: AppHandle, plan: matcher::InjectPlan, settings: Settings, hwnd: isize) {
    let spawned = std::thread::Builder::new()
        .name("quickuuu-inject".to_string())
        .spawn(move || {
            let resolved = evaluate(&plan.content);
            for warning in &resolved.1 {
                log(warning);
            }
            let text = resolved.0;

            let target = if hwnd != 0 {
                hwnd
            } else {
                window::foreground().map(|f| f.hwnd).unwrap_or(0)
            };

            log(&format!(
                "[inject] 请求: group={} item={} 计划回删={} 注入文本长度={} 目标hwnd=0x{:X}",
                plan.group_id,
                plan.item_id,
                plan.backspaces,
                text.chars().count(),
                target
            ));
            let request = inject::request_from_settings(
                &settings,
                target,
                text,
                plan.backspaces,
                plan.typed_tail.clone(),
            );
            let outcome = inject::inject(&request);

            state::with_state(|s| {
                s.matcher.finish_inject();
                if outcome.ok {
                    if let Some((group, item)) = s
                        .groups
                        .find_item(&plan.group_id, &plan.item_id)
                        .map(|(g, i)| (g.id.clone(), i.id.clone()))
                    {
                        if let Some(group) = s.groups.groups.iter_mut().find(|g| g.id == group) {
                            if let Some(item) = group.items.iter_mut().find(|i| i.id == item) {
                                item.stats.use_count += 1;
                                item.stats.last_used_at = Some(chrono::Local::now().to_rfc3339());
                            }
                        }
                    }
                }
            });

            if !outcome.ok {
                log(&format!(
                    "注入失败：{}",
                    outcome
                        .error
                        .clone()
                        .unwrap_or_else(|| "未知错误".to_string())
                ));
            }
            let _ = app.emit(
                EVENT_INJECTED,
                serde_json::json!({
                    "ok": outcome.ok,
                    "method": outcome.method_used,
                    "backspaces": outcome.backspaces_done,
                    "chars": outcome.chars_injected,
                    "error": outcome.error,
                    "label": plan.label,
                }),
            );
        });
    if let Err(e) = spawned {
        log(&format!("注入线程创建失败：{}", e));
    }
}

/// 求值动态变量，返回（文本, 警告）。
fn evaluate(template: &str) -> (String, Vec<String>) {
    let ctx = variable::VariableContext::now_local();
    let result = variable::resolve(template, &ctx);
    let mut warnings = result.warnings;
    if let Some(pending) = result.pending_input {
        warnings.push(format!(
            "{{input:}} 变量暂不可用，已保留原文（提示：{}）",
            pending.prompt
        ));
        return (template.to_string(), warnings);
    }
    (result.text, warnings)
}

// -------------------------- Tauri 命令层 --------------------------

/// 当前运行状态快照。
#[tauri::command]
fn cmd_state_snapshot() -> Option<StateSnapshot> {
    state::with_state(|s| {
        let hooked = s.hooked;
        StateSnapshot::from_state(&*s, hooked)
    })
}

/// 读取配置库。
#[tauri::command]
fn cmd_get_groups() -> Option<GroupsFile> {
    state::with_state(|s| s.groups.clone())
}

/// 读取配置。
#[tauri::command]
fn cmd_get_settings() -> Option<Settings> {
    state::with_state(|s| s.settings.clone())
}

/// 钩子运行状态。
#[tauri::command]
fn cmd_hook_status() -> String {
    match hook::state() {
        hook::HookState::Running => "running".to_string(),
        hook::HookState::Suspended => "suspended".to_string(),
        hook::HookState::Stopped => "stopped".to_string(),
    }
}

/// 启动或重启钩子。
#[tauri::command]
fn cmd_start_hook(app: AppHandle) -> Result<String, String> {
    start_hook(app)?;
    Ok(hook::state().to_string())
}

/// 停止钩子（用于排障）。
#[tauri::command]
fn cmd_stop_hook() -> String {
    stop_hook();
    "stopped".to_string()
}

/// 菜单点击后的注入。
#[tauri::command]
fn cmd_select_candidate(app: AppHandle, index: usize) -> bool {
    let computed = state::with_state(|s| {
        let plan = {
            let RuntimeState { groups, matcher, .. } = &mut *s;
            matcher.select(index, &groups.groups)
        }?;
        let settings = s.settings.clone();
        let hwnd = s.armed_hwnd;
        Some((plan, settings, hwnd))
    })
    .flatten();

    match computed {
        Some((plan, settings, hwnd)) => {
            menu::hide(&app);
            spawn_inject(app, plan, settings, hwnd);
            true
        }
        None => false,
    }
}

/// 按菜单条目 ID 选择。
#[tauri::command]
fn cmd_select_item(app: AppHandle, item_id: String) -> bool {
    let computed = state::with_state(|s| {
        let plan = {
            let RuntimeState { groups, matcher, .. } = &mut *s;
            matcher.select_by_item(&item_id, &groups.groups)
        }?;
        let settings = s.settings.clone();
        let hwnd = s.armed_hwnd;
        Some((plan, settings, hwnd))
    })
    .flatten();

    match computed {
        Some((plan, settings, hwnd)) => {
            menu::hide(&app);
            spawn_inject(app, plan, settings, hwnd);
            true
        }
        None => false,
    }
}

/// 菜单活动上报：鼠标在菜单上移动/悬停时调用，用于重置空闲超时计时。
#[tauri::command]
fn cmd_menu_touch() {
    menu::touch();
}

/// 取消当前触发流程。
#[tauri::command]
fn cmd_cancel(app: AppHandle) -> bool {
    let cancelled = state::with_state(|s| {
        let active = s.matcher.phase() != Phase::Idle;
        s.matcher.reset(matcher::ResetReason::Manual);
        active
    })
    .unwrap_or(false);
    menu::hide(&app);
    cancelled
}

/// 变量求值预览（编辑条目时使用）。
#[tauri::command]
fn cmd_preview_variables(template: String) -> serde_json::Value {
    let (text, warnings) = evaluate(&template);
    serde_json::json!({ "text": text, "warnings": warnings })
}

/// 调试：把文本按字符喂给匹配器，返回状态机决策（不触发真实注入）。
#[tauri::command]
fn cmd_simulate(input: String) -> serde_json::Value {
    let mut trace = Vec::new();
    let result = state::with_state(|s| {
        s.matcher.reset(matcher::ResetReason::Manual);
        for (offset, ch) in input.chars().enumerate() {
            let ev = KeyEvent {
                vk: 0,
                ch: Some(ch),
                ctrl: false,
                alt: false,
                win: false,
                timestamp_ms: (offset as u64 + 1) * 10,
                injected: false,
                swallowed: false,
            };
            let outcome = {
                let RuntimeState { groups, matcher, .. } = &mut *s;
                matcher.feed(&ev, &groups.groups)
            };
            let desc = match &outcome {
                Outcome::Ignored => "ignored".to_string(),
                Outcome::Armed { prefix } => format!("armed({})", prefix),
                Outcome::Selecting { second_chars, candidates, .. } => {
                    format!("selecting({}):{}", second_chars, candidates.len())
                }
                Outcome::MenuOpen { second_chars, candidates, .. } => {
                    format!("menu({}):{}", second_chars, candidates.len())
                }
                Outcome::DirectInject { plan } => format!("inject:{}", plan.label),
                Outcome::Cancelled { reason } => format!("cancelled:{}", reason.as_str()),
            };
            trace.push(format!("{}→{}", ch, desc));
            if matches!(outcome, Outcome::DirectInject { .. }) {
                s.matcher.finish_inject();
            }
        }
        s.matcher.reset(matcher::ResetReason::Manual);
        trace
    });
    serde_json::json!({ "trace": result.unwrap_or_default() })
}

// ---------- 文件落盘辅助命令：导出文件 / 打开目录 / 诊断包 ----------

/// 导出目录：用户文档目录下的 Quickuuu 子目录，不存在时自动创建。
fn export_dir() -> std::path::PathBuf {
    let base = std::env::var("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("Documents").join("Quickuuu");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 文件名友好的时间戳（纯 ASCII，避免平台编码差异）。
fn file_stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// 统计组数 / 条目总数 / 钩子运行状态。
fn runtime_counts() -> (bool, usize, usize) {
    state::with_state(|s| {
        (
            s.hooked,
            s.groups.groups.len(),
            s.groups.groups.iter().map(|g| g.items.len()).sum::<usize>(),
        )
    })
    .unwrap_or((false, 0, 0))
}

/// 把当前快捷键组写入导出目录下的 JSON 文件，返回写入的绝对路径。
#[tauri::command]
fn cmd_export_groups_file() -> Result<String, String> {
    let text = state::with_state(|s| serde_json::to_string_pretty(&s.groups))
        .ok_or_else(|| "运行状态未初始化".to_string())?
        .map_err(|e| format!("序列化失败：{}", e))?;
    std::fs::create_dir_all(export_dir()).map_err(|e| format!("创建导出目录失败：{}", e))?;
    let path = export_dir().join(format!("quickuuu-groups-{}.json", file_stamp()));
    std::fs::write(&path, text).map_err(|e| format!("写入文件失败：{}", e))?;
    Ok(path.to_string_lossy().to_string())
}

/// 在资源管理器中定位文件，或直接打开目录。
#[tauri::command]
fn cmd_reveal_path(path: String) -> Result<(), String> {
    let target = std::path::Path::new(&path);
    if !target.exists() {
        return Err(format!("文件不存在：{}", path));
    }
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("explorer.exe");
        if target.is_dir() {
            cmd.arg(&path);
        } else {
            cmd.arg(format!("/select,{}", path));
        }
        cmd.spawn()
            .map_err(|e| format!("打开资源管理器失败：{}", e))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        Err("当前平台暂不支持打开资源管理器".to_string())
    }
}

/// 关键路径与运行摘要，供诊断页展示。
#[tauri::command]
fn cmd_paths() -> serde_json::Value {
    let (hooked, group_count, item_count) = runtime_counts();
    serde_json::json!({
        "data_dir": storage::data_dir().to_string_lossy(),
        "groups_file": storage::groups_path().to_string_lossy(),
        "settings_file": storage::settings_path().to_string_lossy(),
        "backups_dir": storage::backups_dir().to_string_lossy(),
        "logs_dir": storage::logs_dir().to_string_lossy(),
        "export_dir": export_dir().to_string_lossy(),
        "hooked": hooked,
        "group_count": group_count,
        "item_count": item_count,
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// 生成诊断包：日志 + 设置副本 + 摘要，不含条目正文。
#[tauri::command]
fn cmd_export_diagnostics() -> Result<String, String> {
    let dir = export_dir().join(format!("diagnostic-{}", file_stamp()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建诊断目录失败：{}", e))?;

    let mut copied = 0usize;
    if let Ok(entries) = std::fs::read_dir(storage::logs_dir()) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let name = entry.file_name();
                if let Ok(bytes) = std::fs::read(&path) {
                    if std::fs::write(dir.join(&name), bytes).is_ok() {
                        copied += 1;
                    }
                }
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(storage::settings_path()) {
        let _ = std::fs::write(dir.join("settings.json"), text);
    }

    let (hooked, group_count, item_count) = runtime_counts();
    let summary = format!(
        "Quickuuu 诊断摘要\n版本：{}\n生成时间：{}\n钩子运行：{}\n组数：{}\n条目总数：{}\n纳入日志文件：{}\n数据目录：{}\n日志目录：{}\n说明：本诊断包不包含条目正文内容。\n",
        env!("CARGO_PKG_VERSION"),
        chrono::Local::now().to_rfc3339(),
        if hooked { "是" } else { "否" },
        group_count,
        item_count,
        copied,
        storage::data_dir().to_string_lossy(),
        storage::logs_dir().to_string_lossy(),
    );
    std::fs::write(dir.join("诊断摘要.txt"), summary)
        .map_err(|e| format!("写入摘要失败：{}", e))?;
    Ok(dir.to_string_lossy().to_string())
}

/// 生成标题栏同款「蓝底白 Q」图标像素（RGBA8），不依赖任何图片解码库。
///
/// 标题栏图标是 CSS 的 140 度渐变蓝方块 + 白色 Q 字，这里用同样的配色和几何
/// 比例在内存里画出来，保证窗口、任务栏与标题栏视觉完全一致。
fn app_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut buf = vec![0u8; (size * size * 4) as usize];

    // 与 CSS 一致的渐变色：#0A84E0 -> #005A9E
    let top = [10.0f32, 132.0, 224.0];
    let bottom = [0.0f32, 90.0, 158.0];
    let radius = s * 0.22; // 18px 图标 5px 圆角，约 28%，这里取 22% 更圆润。
    let cx = s * 0.5;
    let cy = s * 0.47;
    let outer = s * 0.305;
    let inner = s * 0.205;
    // Q 的尾巴：从环右下角斜向右下的圆头线段。
    let tail_a = (s * 0.60, s * 0.58);
    let tail_b = (s * 0.77, s * 0.77);
    let tail_half = s * 0.055;

    // 点在圆角矩形内（圆角半径 radius）。
    let in_round_rect = |x: f32, y: f32| -> bool {
        let inset = radius;
        let dx = if x < inset {
            inset - x
        } else if x > s - inset {
            x - (s - inset)
        } else {
            0.0
        };
        let dy = if y < inset {
            inset - y
        } else if y > s - inset {
            y - (s - inset)
        } else {
            0.0
        };
        if dx == 0.0 || dy == 0.0 {
            x >= 0.0 && y >= 0.0 && x <= s && y <= s
        } else {
            dx * dx + dy * dy <= radius * radius
        }
    };

    // 点到线段的距离。
    let seg_dist = |px: f32, py: f32| -> f32 {
        let (ax, ay) = tail_a;
        let (bx, by) = tail_b;
        let vx = bx - ax;
        let vy = by - ay;
        let wx = px - ax;
        let wy = py - ay;
        let len2 = vx * vx + vy * vy;
        let t = ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0);
        let dx = px - (ax + t * vx);
        let dy = py - (ay + t * vy);
        (dx * dx + dy * dy).sqrt()
    };

    // 白色 Q 笔画：圆环 + 尾巴。
    let in_glyph = |x: f32, y: f32| -> bool {
        let dx = x - cx;
        let dy = y - cy;
        let d = (dx * dx + dy * dy).sqrt();
        let ring = d <= outer && d >= inner;
        ring || seg_dist(x, y) <= tail_half
    };

    // 2x2 超采样做抗锯齿。
    let offsets = [(-0.25f32, -0.25f32), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)];
    for y in 0..size {
        for x in 0..size {
            let mut alpha = 0f32;
            let mut glyph = 0f32;
            let mut r = 0f32;
            let mut g = 0f32;
            let mut b = 0f32;
            for (ox, oy) in offsets.iter() {
                let px = x as f32 + 0.5 + ox;
                let py = y as f32 + 0.5 + oy;
                if !in_round_rect(px, py) {
                    continue;
                }
                alpha += 1.0;
                let t = ((px + py) / (2.0 * s)).clamp(0.0, 1.0);
                if in_glyph(px, py) {
                    glyph += 1.0;
                    r += 255.0;
                    g += 255.0;
                    b += 255.0;
                } else {
                    r += top[0] + (bottom[0] - top[0]) * t;
                    g += top[1] + (bottom[1] - top[1]) * t;
                    b += top[2] + (bottom[2] - top[2]) * t;
                }
            }
            let idx = ((y * size + x) * 4) as usize;
            if alpha > 0.0 {
                buf[idx] = (r / alpha).round() as u8;
                buf[idx + 1] = (g / alpha).round() as u8;
                buf[idx + 2] = (b / alpha).round() as u8;
                buf[idx + 3] = (alpha / 4.0 * 255.0).round() as u8;
            }
            let _ = glyph;
        }
    }
    buf
}

/// 为所有窗口统一应用图标，使任务栏、窗口切换器与标题栏的蓝底 Q 标志保持一致。
fn apply_window_icon(app: &AppHandle) {
    use tauri::Manager as _;

    let size = 64u32;
    let rgba = app_icon_rgba(size);
    for label in ["main", "menu"] {
        let Some(window) = app.get_webview_window(label) else {
            continue;
        };
        let icon = tauri::image::Image::new_owned(rgba.clone(), size, size);
        if let Err(e) = window.set_icon(icon) {
            log(&format!("窗口 {} 图标设置失败：{}", label, e));
        }
    }
}

// ---------- 托盘与窗口关闭逻辑 ----------

/// 托盘菜单项 ID：显示主窗口。
const TRAY_ID_SHOW: &str = "tray_show";
/// 托盘菜单项 ID：退出程序。
const TRAY_ID_QUIT: &str = "tray_quit";

/// 显示并激活主窗口（从托盘恢复，同时恢复任务栏图标）。
fn show_main_window(app: &AppHandle) {
    use tauri::Manager as _;
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_skip_taskbar(false);
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        log("托盘操作：显示主窗口");
    } else {
        log("托盘操作：未找到主窗口");
    }
}

/// 真正结束进程（只有托盘菜单「退出软件」与设置里「关闭即最小化」关闭时才走这里）。
fn quit_app(app: &AppHandle) {
    log("托盘操作：退出程序");
    stop_hook();
    app.exit(0);
}

/// 创建常驻托盘图标与右键菜单。
fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let show = MenuItem::with_id(app, TRAY_ID_SHOW, "显示/打开主窗口", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, TRAY_ID_QUIT, "退出软件", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let mut builder = TrayIconBuilder::with_id("quickuuu-tray")
        .tooltip("Quickuuu")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            TRAY_ID_SHOW => show_main_window(app),
            TRAY_ID_QUIT => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    // 复用打包的蓝底白 Q 图标，避免托盘出现默认 Tauri 图标。
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// 关闭按钮行为：按设置决定仅隐藏窗口（任务栏图标随之消失），否则正常退出。
fn install_close_handler(app: &AppHandle) {
    use tauri::Manager as _;
    if let Some(win) = app.get_webview_window("main") {
        let window = win.clone();
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let minimize = state::with_state(|s| s.settings.startup.minimize_to_tray)
                    .unwrap_or(true);
                if minimize {
                    api.prevent_close();
                    let _ = window.hide();
                    log("关闭按钮：已缩到托盘（窗口隐藏，任务栏图标已移除）");
                } else {
                    stop_hook();
                    log("关闭按钮：已按设置关闭「关闭即最小化到托盘」，程序退出");
                }
            }
        });
    } else {
        log("关闭按钮：未找到主窗口，跳过关闭行为注册");
    }
}

/// 应用入口。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 没有控制台时 panic 信息会丢失，先挂一个钩子把崩溃原因写进日志文件。
    std::panic::set_hook(Box::new(|info| {
        log(&format!("发生未捕获错误：{}", info));
    }));

    // 单实例守护：已有实例在跑时，唤起并前置它的主窗口，本进程直接退出，
    // 避免出现两个进程同时装键盘钩子、互相抢输入与托盘图标。
    if !single_instance::try_acquire() {
        log("检测到 Quickuuu 已在运行：已唤起其主窗口，本次启动中止");
        return;
    }

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            cmd_state_snapshot,
            cmd_get_groups,
            cmd_get_settings,
            cmd_hook_status,
            cmd_start_hook,
            cmd_stop_hook,
            cmd_select_candidate,
            cmd_select_item,
            cmd_cancel,
            cmd_preview_variables,
            cmd_simulate,
            cmd_upsert_group,
            cmd_delete_group,
            cmd_set_group_enabled,
            cmd_upsert_item,
            cmd_delete_item,
            cmd_save_settings,
            cmd_export_groups,
            cmd_import_preview,
            cmd_import_apply,
            cmd_export_groups_file,
            cmd_import_preview_xlsx,
            cmd_import_apply_xlsx,
            cmd_export_groups_xlsx,
            cmd_menu_touch,
            cmd_reveal_path,
            cmd_paths,
            cmd_export_diagnostics,
            cmd_build_stamp,
            cmd_menu_fit,
        ])
        .setup(|app| {
            let warnings = bootstrap();
            for warning in &warnings {
                log(warning);
            }
            log(&format!(
                "数据目录：{}",
                storage::data_dir().to_string_lossy()
            ));
            if let Err(e) = start_hook(app.handle().clone()) {
                log(&format!("钩子安装失败：{}", e));
            }

            // 任务栏 / 窗口图标统一使用打包的蓝底白 Q 图标，避免出现默认 Tauri 图标。
            apply_window_icon(app.handle());

            // 常驻托盘图标：右键菜单提供「显示/打开主窗口」与「退出软件」。
            if let Err(e) = setup_tray(app.handle()) {
                log(&format!("托盘图标创建失败：{}", e));
            } else {
                log("托盘图标已创建（菜单项：显示/打开主窗口、退出软件）");
            }

            // 关闭按钮行为：默认缩到托盘（隐藏窗口与任务栏图标），可经设置页关闭。
            install_close_handler(app.handle());

        // 重复启动时由新进程 SetEvent 唤回：把主窗口从托盘/最小化状态拉起并前置。
        let activate_handle = app.handle().clone();
        single_instance::spawn_activation_watcher(move || {
            use tauri::Manager as _;
            match activate_handle.get_webview_window("main") {
                Some(win) => {
                    let _ = win.set_skip_taskbar(false);
                    let _ = win.show();
                    let _ = win.unminimize();
                    // 先置顶再取消置顶，绕过 Windows 对后台进程 SetForegroundWindow 的限制。
                    let _ = win.set_always_on_top(true);
                    let _ = win.set_always_on_top(false);
                    let _ = win.set_focus();
                    log("重复启动已拦截：已唤起并前置主窗口");
                }
                None => log("重复启动已拦截，未找到主窗口，无法前置"),
            }
        });

            // 仅调试构建：允许通过环境变量驱动前端做自动化验证。
            // QUICKUUU_OPEN_PAGE 直接跳到指定功能页；QUICKUUU_DEBUG_JS 执行指定 JS 文件。
            // release 构建不编译这段。
            #[cfg(debug_assertions)]
            if let Ok(page) = std::env::var("QUICKUUU_OPEN_PAGE") {
                use tauri::Manager as _;
                if let Some(w) = app.get_webview_window("main") {
                    let js = format!(
                        "setTimeout(function(){{var el=document.querySelector('.navitem[data-page=\"{page}\"]');if(el)el.click();}},900);"
                    );
                    let _ = w.eval(&js);
                }
            }
            #[cfg(debug_assertions)]
            if let Ok(script_path) = std::env::var("QUICKUUU_DEBUG_JS") {
                use tauri::Manager as _;
                if let Ok(code) = std::fs::read_to_string(&script_path) {
                    if let Some(w) = app.get_webview_window("main") {
                        let wrapped = format!("setTimeout(function(){{ {code} }}, 1500);");
                        let _ = w.eval(&wrapped);
                    }
                } else {
                    log("调试脚本读取失败");
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Quickuuu 启动失败")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_hook();
            }
        });
}

/// 编译期固定的构建时间戳（Unix 秒）。
///
/// 由 build.rs 通过 `cargo:rustc-env=QUICKUUU_BUILD_TS` 在编译时写进二进制。
/// 运行期不再读取系统时间，因此同一次构建里反复点击版本号，这段内容恒定不变；
/// 重新编译后才会更新。
#[tauri::command]
fn cmd_build_stamp() -> u64 {
    option_env!("QUICKUUU_BUILD_TS")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// 前端实测菜单内容高度后回调：按真实高度校正菜单窗口并重新贴靠光标。
#[tauri::command]
fn cmd_menu_fit(app: tauri::AppHandle, height: f64) -> Result<(), String> {
    crate::menu::fit_to_content(&app, height)
}

// ---------- 组与条目增删改查 ----------

/// 把当前组配置落盘并同步回运行状态。
///
/// 落盘走 `storage::save_groups`（临时文件 + 原子重命名 + 备份裁剪），
/// 成功后用带新 `revision` 的副本替换内存状态，避免内存与磁盘不一致。
fn commit_groups(state: &mut RuntimeState) -> Result<GroupsFile, String> {
    let mut next = state.groups.clone();
    storage::save_groups(&mut next).map_err(|e| format!("写入 groups.json 失败：{}", e))?;
    state.groups = next;
    state.sync_matcher_config();
    Ok(state.groups.clone())
}

/// 现在时间（本地时间 RFC 3339，与条目统计时间保持同一格式）。
fn now_stamp() -> String {
    chrono::Local::now().to_rfc3339()
}

/// 新建或更新一个组；已存在的 id 仅更新元信息，保留其条目。
#[tauri::command]
fn cmd_upsert_group(group: Group) -> Result<GroupsFile, String> {
    model::validate_trigger(&group.trigger)?;
    model::validate_group_name(&group.name)?;

    state::with_state(|s| {
        let mut incoming = group.clone();
        if incoming.id.trim().is_empty() {
            incoming.id = uuid::Uuid::new_v4().to_string();
        }
        if incoming.created_at.trim().is_empty() {
            incoming.created_at = now_stamp();
        }
        incoming.updated_at = now_stamp();

        // 触发字段唯一性：同一触发字段不允许出现两个组。
        if let Some(other) = s.groups.find_group(&incoming.trigger) {
            if other.id != incoming.id {
                return Err(format!("触发字段 {} 已被组「{}」占用", incoming.trigger, other.name));
            }
        }

        match s.groups.groups.iter_mut().find(|g| g.id == incoming.id) {
            Some(existing) => {
                existing.trigger = incoming.trigger;
                existing.name = incoming.name;
                existing.description = incoming.description;
                existing.enabled = incoming.enabled;
                existing.order = incoming.order;
                existing.updated_at = incoming.updated_at;
            }
            None => {
                if incoming.order == 0 {
                    incoming.order = s.groups.groups.len() as i64 + 1;
                }
                s.groups.groups.push(incoming);
            }
        }

        model::validate_groups(&s.groups)?;
        commit_groups(s)
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 删除一个组（连同其全部条目），返回删除后的完整组配置。
#[tauri::command]
fn cmd_delete_group(group_id: String) -> Result<GroupsFile, String> {
    state::with_state(|s| {
        let before = s.groups.groups.len();
        s.groups.groups.retain(|g| g.id != group_id);
        if s.groups.groups.len() == before {
            return Err(format!("组 {} 不存在", group_id));
        }
        commit_groups(s)
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 启动 / 禁用某个组。
#[tauri::command]
fn cmd_set_group_enabled(group_id: String, enabled: bool) -> Result<GroupsFile, String> {
    state::with_state(|s| {
        match s.groups.groups.iter_mut().find(|g| g.id == group_id) {
            Some(group) => {
                group.enabled = enabled;
                group.updated_at = now_stamp();
            }
            None => return Err(format!("组 {} 不存在", group_id)),
        }
        commit_groups(s)
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 新建或更新组内条目；已存在同 id 时保留创建时间与使用统计。
#[tauri::command]
fn cmd_upsert_item(group_id: String, item: Item) -> Result<GroupsFile, String> {
    model::validate_item(&item)?;

    state::with_state(|s| {
        let mut incoming = item.clone();
        if incoming.id.trim().is_empty() {
            incoming.id = uuid::Uuid::new_v4().to_string();
        }
        if incoming.created_at.trim().is_empty() {
            incoming.created_at = now_stamp();
        }
        incoming.updated_at = now_stamp();

        let group = s
            .groups
            .groups
            .iter_mut()
            .find(|g| g.id == group_id)
            .ok_or_else(|| format!("组 {} 不存在", group_id))?;

        match group.items.iter_mut().find(|i| i.id == incoming.id) {
            Some(existing) => {
                existing.label = incoming.label;
                existing.content = incoming.content;
                existing.remark = incoming.remark;
                existing.enabled = incoming.enabled;
                existing.hotkey_hint = incoming.hotkey_hint;
                existing.completion = incoming.completion;
                existing.updated_at = incoming.updated_at;
                if incoming.order != 0 {
                    existing.order = incoming.order;
                }
            }
            None => {
                if incoming.order == 0 {
                    incoming.order = group.items.len() as i64 + 1;
                }
                group.items.push(incoming);
            }
        }

        model::validate_groups(&s.groups)?;
        commit_groups(s)
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 删除组内某个条目。
#[tauri::command]
fn cmd_delete_item(group_id: String, item_id: String) -> Result<GroupsFile, String> {
    state::with_state(|s| {
        let group = s
            .groups
            .groups
            .iter_mut()
            .find(|g| g.id == group_id)
            .ok_or_else(|| format!("组 {} 不存在", group_id))?;
        let before = group.items.len();
        group.items.retain(|i| i.id != item_id);
        if group.items.len() == before {
            return Err(format!("条目 {} 不存在", item_id));
        }
        commit_groups(s)
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 保存外观 / 触发 / 行为等全部设置并同步到匹配器。
#[tauri::command]
fn cmd_save_settings(settings: Settings) -> Result<Settings, String> {
    model::validate_prefix(&settings.trigger.prefix_char)?;
    storage::save_settings(&settings).map_err(|e| format!("写入 settings.json 失败：{}", e))?;
    state::with_state(|s| {
        s.settings = settings.clone();
        s.sync_matcher_config();
        s.settings.clone()
    })
    .ok_or_else(|| "运行状态未初始化".to_string())
}

// ---------- 导入导出（接口保留） ----------

/// 合并统计，供导入预览与结果回显使用。
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct MergeReport {
    /// 新建组数。
    pub added_groups: usize,
    /// 覆盖已有组数。
    pub updated_groups: usize,
    /// 新建条目数。
    pub added_items: usize,
    /// 覆盖已有条目数。
    pub updated_items: usize,
}

impl MergeReport {
    /// 总变更量，用于判断导入是否产生了实际效果。
    pub fn changed(&self) -> usize {
        self.added_groups + self.updated_groups + self.added_items + self.updated_items
    }
}

/// 覆盖合并：组按 `trigger` 匹配，条目按 `label` 匹配，命中即整体覆盖。
pub fn merge_groups(current: &mut GroupsFile, incoming: &GroupsFile) -> MergeReport {
    let mut report = MergeReport::default();
    for src_group in &incoming.groups {
        match current
            .groups
            .iter_mut()
            .find(|g| g.trigger == src_group.trigger)
        {
            Some(dst_group) => {
                dst_group.name = src_group.name.clone();
                dst_group.description = src_group.description.clone();
                dst_group.enabled = src_group.enabled;
                dst_group.updated_at = src_group.updated_at.clone();
                report.updated_groups += 1;

                for src_item in &src_group.items {
                    match dst_group.items.iter_mut().find(|i| i.label == src_item.label) {
                        Some(dst_item) => {
                            *dst_item = src_item.clone();
                            dst_item.id = src_item.id.clone();
                            report.updated_items += 1;
                        }
                        None => {
                            dst_group.items.push(src_item.clone());
                            report.added_items += 1;
                        }
                    }
                }
            }
            None => {
                current.groups.push(src_group.clone());
                report.added_groups += 1;
                report.added_items += src_group.items.len();
            }
        }
    }
    report
}

/// 把当前组配置导出为 JSON 文本（xlsx 导出待批量导入导出规范落地后接入）。
#[tauri::command]
fn cmd_export_groups() -> Result<String, String> {
    state::with_state(|s| serde_json::to_string_pretty(&s.groups).map_err(|e| e.to_string()))
        .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 解析并校验待导入的 JSON 文本，仅做演练，不落盘。
#[tauri::command]
fn cmd_import_preview(json: String) -> Result<serde_json::Value, String> {
    let parsed: GroupsFile = serde_json::from_str(&json).map_err(|e| format!("JSON 解析失败：{}", e))?;
    model::validate_groups(&parsed)?;
    let report = state::with_state(|s| {
        let mut probe = s.groups.clone();
        merge_groups(&mut probe, &parsed)
    })
    .ok_or_else(|| "运行状态未初始化".to_string())?;
    Ok(serde_json::json!({ "report": report, "group_count": parsed.groups.len() }))
}

/// 覆盖合并导入：先生成报告，再落盘，最后同步运行时状态。
#[tauri::command]
fn cmd_import_apply(json: String) -> Result<serde_json::Value, String> {
    let parsed: GroupsFile = serde_json::from_str(&json).map_err(|e| format!("JSON 解析失败：{}", e))?;
    model::validate_groups(&parsed)?;
    state::with_state(|s| {
        let report = merge_groups(&mut s.groups, &parsed);
        if report.changed() == 0 {
            return Ok(serde_json::json!({ "report": report, "skipped": true }));
        }
        let backup = storage::backup_file(&storage::groups_path(), "import")
            .map_err(|e| format!("生成导入前快照失败：{}", e))?;
        let groups = commit_groups(s)?;
        Ok(serde_json::json!({
            "report": report,
            "backup": backup.map(|p| p.to_string_lossy().to_string()),
            "groups": groups,
        }))
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}


// ---------- xlsx 批量导入导出 ----------

/// 解析 xlsx 并演练合并结果，不落盘。
#[tauri::command]
fn cmd_import_preview_xlsx(bytes: Vec<u8>) -> Result<serde_json::Value, String> {
    let parsed = xlsx::parse(&bytes)?;
    model::validate_groups(&parsed.file)?;
    let group_count = parsed.file.groups.len();
    let item_count: usize = parsed.file.groups.iter().map(|g| g.items.len()).sum();
    let infos = parsed.rows.clone();
    let warnings = parsed.warnings.clone();

    let report = state::with_state(|s| {
        let mut target = s.groups.clone();
        merge_groups(&mut target, &parsed.file)
    })
    .ok_or_else(|| "运行状态未初始化".to_string())?;

    let rows: Vec<serde_json::Value> = infos
        .iter()
        .map(|r| {
            let mut status = r.status.clone();
            if status == "new" {
                let exists = state::with_state(|s| {
                    s.groups
                        .groups
                        .iter()
                        .find(|g| g.trigger == r.trigger)
                        .map(|g| g.items.iter().any(|i| i.label == r.label))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
                if exists {
                    status = "upd".to_string();
                }
            }
            serde_json::json!({
                "line": r.line,
                "status": status,
                "trigger": r.trigger,
                "group_name": r.group_name,
                "label": r.label,
                "content": r.content,
                "enabled": r.enabled,
                "remark": r.remark,
                "message": r.message,
            })
        })
        .collect();

    Ok(serde_json::json!({
        "report": report,
        "rows": rows,
        "group_count": group_count,
        "item_count": item_count,
        "warnings": warnings,
    }))
}

/// 应用 xlsx 导入：校验 -> 合并落盘 -> 同步运行态。
#[tauri::command]
fn cmd_import_apply_xlsx(bytes: Vec<u8>) -> Result<serde_json::Value, String> {
    let parsed = xlsx::parse(&bytes)?;
    model::validate_groups(&parsed.file)?;
    state::with_state(|s| {
        let report = merge_groups(&mut s.groups, &parsed.file);
        if report.changed() == 0 {
            return Ok(serde_json::json!({
                "report": report,
                "skipped": true,
                "warnings": parsed.warnings,
            }));
        }
        let backup = storage::backup_file(&storage::groups_path(), "import")
            .map_err(|e| format!("生成导入前快照失败：{}", e))?;
        let groups = commit_groups(s)?;
        Ok(serde_json::json!({
            "report": report,
            "warnings": parsed.warnings,
            "backup": backup.map(|p| p.to_string_lossy().to_string()),
            "groups": groups,
        }))
    })
    .unwrap_or_else(|| Err("运行状态未初始化".to_string()))
}

/// 导出 xlsx 到软件根目录（exe 所在目录）；目录不可写时回落到文档导出目录。
#[tauri::command]
fn cmd_export_groups_xlsx() -> Result<serde_json::Value, String> {
    let groups = state::with_state(|s| s.groups.clone())
        .ok_or_else(|| "运行状态未初始化".to_string())?;
    let bytes = xlsx::build(&groups)?;
    let file_name = format!("Quickuuu-快捷键-{}.xlsx", file_stamp());

    let mut fallback = false;
    let path = match std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        Some(dir) => {
            let target = dir.join(&file_name);
            match std::fs::write(&target, &bytes) {
                Ok(_) => target,
                Err(e) => {
                    log(&format!("写入软件根目录失败（{}），回落到导出目录", e));
                    fallback = true;
                    write_export_fallback(&file_name, &bytes)?
                }
            }
        }
        None => {
            fallback = true;
            write_export_fallback(&file_name, &bytes)?
        }
    };
    log(&format!("xlsx 已导出：{}", path.to_string_lossy()));
    Ok(serde_json::json!({
        "path": path.to_string_lossy(),
        "fallback": fallback,
        "groups": groups.groups.len(),
        "items": groups.groups.iter().map(|g| g.items.len()).sum::<usize>(),
    }))
}

/// 写入文档导出目录，作为软件根目录不可写时的兜底位置。
fn write_export_fallback(name: &str, bytes: &[u8]) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(export_dir()).map_err(|e| format!("创建导出目录失败：{}", e))?;
    let target = export_dir().join(name);
    std::fs::write(&target, bytes).map_err(|e| format!("写入文件失败：{}", e))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_plain_text_unchanged() {
        let (text, warnings) = evaluate("纯文本");
        assert_eq!(text, "纯文本");
        assert!(warnings.is_empty());
    }

    #[test]
    fn evaluate_variable_replaced() {
        let (text, _) = evaluate("年份{year}");
        assert!(!text.contains("{year}"));
    }

    #[test]
    fn hook_state_starts_stopped() {
        assert_eq!(hook::state(), hook::HookState::Stopped);
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn group(trigger: &str, name: &str, labels: &[&str]) -> Group {
        Group {
            id: format!("g_{trigger}"),
            trigger: trigger.to_string(),
            name: name.to_string(),
            description: None,
            enabled: true,
            order: 1,
            created_at: String::new(),
            updated_at: String::new(),
            items: labels
                .iter()
                .map(|label| Item {
                    id: format!("i_{label}"),
                    label: label.to_string(),
                    content: format!("正文-{label}"),
                    remark: None,
                    enabled: true,
                    order: 1,
                    hotkey_hint: None,
                    completion: false,
                    created_at: String::new(),
                    updated_at: String::new(),
                    stats: Default::default(),
                })
                .collect(),
        }
    }

    fn file(groups: Vec<Group>) -> GroupsFile {
        GroupsFile {
            schema_version: model::SCHEMA_VERSION,
            revision: 1,
            groups,
        }
    }

    #[test]
    fn merge_adds_new_group_and_items() {
        let mut current = file(vec![group("u", "旧组", &["a"])]);
        let incoming = file(vec![group("s", "新组", &["x", "y"])]);
        let report = merge_groups(&mut current, &incoming);
        assert_eq!(report.added_groups, 1);
        assert_eq!(report.added_items, 2);
        assert_eq!(report.updated_groups, 0);
        assert_eq!(current.groups.len(), 2);
    }

    #[test]
    fn merge_overwrites_same_trigger_and_label() {
        let mut current = file(vec![group("u", "旧组", &["a"])]);
        let mut incoming_group = group("u", "改名组", &["a", "b"]);
        incoming_group.items[0].content = "新内容".to_string();
        let incoming = file(vec![incoming_group]);

        let report = merge_groups(&mut current, &incoming);
        assert_eq!(report.updated_groups, 1);
        assert_eq!(report.updated_items, 1);
        assert_eq!(report.added_items, 1);
        assert_eq!(current.groups[0].name, "改名组");
        assert_eq!(current.groups[0].items[0].content, "新内容");
        assert_eq!(current.groups[0].items.len(), 2);
    }

    #[test]
    fn merge_report_changed_flag() {
        let mut current = file(vec![group("u", "同组", &["a"])]);
        let incoming = file(vec![group("u", "同组", &["a"])]);
        let report = merge_groups(&mut current, &incoming);
        assert_eq!(report.added_groups + report.added_items, 0);
        assert!(report.changed() > 0);
    }
}
