//! 候选菜单窗口
//!
//! 菜单为独立 Tauri 窗口（label = `menu`）：无边框、透明、置顶、不进任务栏、
//! 不抢焦点。位置以系统插入符矩形为锚点，向下偏移 4 逻辑像素；下方空间不足
//! 时向上弹出，横向超出屏幕时向内收拢。

use crate::matcher::Candidate;
use crate::model::AppearanceSettings;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Position, Size, WebviewWindow};

/// 菜单窗口标签（与 tauri.conf.json 一致）。
pub const MENU_LABEL: &str = "menu";
/// 菜单数据事件名。
pub const EVENT_MENU: &str = "quickuuu://menu";
/// 菜单关闭事件名。
pub const EVENT_MENU_CLOSE: &str = "quickuuu://menu-close";
/// 菜单高亮项变更事件名。
pub const EVENT_MENU_SELECT: &str = "quickuuu://menu-select";

/// 菜单代数：每次显示或隐藏自增，超时守护线程据此判断自己是否已过期。
static MENU_GENERATION: AtomicU64 = AtomicU64::new(0);
/// 菜单最近一次用户活动（按键、过滤输入、鼠标悬停）的时刻，单位毫秒。
static LAST_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);
/// 进程启动时刻，用于把 `Instant` 换算成可跨线程比较的毫秒计数。
static CLOCK_ORIGIN: OnceLock<Instant> = OnceLock::new();

/// 当前时刻（相对进程启动的毫秒数）。
fn now_ms() -> u64 {
    CLOCK_ORIGIN
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// 记录一次菜单活动，把空闲超时计时归零。
///
/// 由三处调用：菜单弹出/刷新、菜单期按键（hook 吞键时）、鼠标在菜单上移动。
pub fn touch() {
    LAST_ACTIVITY_MS.store(now_ms(), Ordering::SeqCst);
}

/// 菜单窗口当前是否可见。
fn menu_visible(app: &AppHandle) -> bool {
    app.get_webview_window(MENU_LABEL)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}

/// 启动空闲超时守护：静置超过 `timeout_ms` 且期间无任何活动，则自动关闭菜单。
///
/// 采用 100ms 轮询而非一次性定时，是为了配合「最后一次操作后计时」的语义：
/// 计时源是 `LAST_ACTIVITY_MS`，任何活动都会把它推到未来，守护线程无需重建。
/// 每次显示/隐藏都会自增代数，使仍在轮询的旧守护线程立刻退出，避免多线程叠积。
fn arm_timeout(app: &AppHandle, timeout_ms: u64) {
    let generation = MENU_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    let timeout = timeout_ms.max(1);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        if MENU_GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        if !menu_visible(&app) {
            return;
        }
        let idle = now_ms().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::SeqCst));
        if idle >= timeout {
            crate::log(&format!(
                "[menu] 无操作 {}ms 达到超时阈值 {}ms，自动关闭",
                idle, timeout
            ));
            hide(&app);
            return;
        }
    });
}

/// 菜单窗口宽度（逻辑像素，与 tauri.conf.json 中菜单窗口一致）。
/// 取 330 对齐软件内「菜单预览」页：预览宽度 330、圆角 8px、阴影同级。
pub const MENU_WIDTH: f64 = 330.0;
/// 标题区高度（逻辑像素）。
/// 对应预览页 .menu-head 实测 30px + 主体 4px 内边距的余量；原 64 会把首行整体下推，
/// 视觉上形成「左右内边距过大」，是预览页与实际弹窗的主要差异来源。
pub const HEADER_HEIGHT: f64 = 34.0;
/// 单行高度（逻辑像素）。
/// 对应预览页带描述行实测 43px（标题 16px + 描述 14px + 行内上下内边距）。
pub const ROW_HEIGHT: f64 = 43.0;
/// 窗口底部留白（逻辑像素）。
/// 对应预览页 .menu-body 的 4px 下内边距。
pub const FOOTER_PADDING: f64 = 4.0;
/// 窗口高度下限（逻辑像素）。
pub const MIN_MENU_HEIGHT: f64 = 96.0;
/// 窗口高度上限（逻辑像素，与 tauri.conf.json 中菜单窗口默认高度一致）。
pub const MAX_MENU_HEIGHT: f64 = 420.0;

/// 按候选条数计算菜单窗口高度：随条数增长，并夹在 [MIN, max_height] 区间内。
pub fn menu_height(count: usize, max_height: f64) -> f64 {
    let raw = HEADER_HEIGHT + ROW_HEIGHT * count as f64 + FOOTER_PADDING;
    let upper = max_height.max(MIN_MENU_HEIGHT);
    raw.clamp(MIN_MENU_HEIGHT, upper)
}

/// 同步菜单窗口高度与当前高亮项。
///
/// 高度随候选条数收缩，避免透明窗口残留可点击的空白区域；
/// 高亮项通过 `quickuuu://menu-select` 事件下发，由前端更新选中样式。
pub fn sync_selection(
    app: &AppHandle,
    count: usize,
    selected: usize,
    appearance: &AppearanceSettings,
    max_rows: usize,
) -> Result<(), String> {
    let window = app
        .get_webview_window(MENU_LABEL)
        .ok_or_else(|| "菜单窗口不存在".to_string())?;
    let width = appearance.menu_width as f64;
    // 可见行数由「菜单最多条目」限制，候选更多时窗口不再变高，改由菜单内滚动查看。
    let rows = count.min(max_rows.max(1));
    let height = menu_height(rows, appearance.menu_max_height as f64);
    let _ = window.set_size(Size::Logical(LogicalSize::new(width, height)));
    app.emit_to(
        MENU_LABEL,
        EVENT_MENU_SELECT,
        serde_json::json!({ "selected": selected }),
    )
    .map_err(|e| e.to_string())
}

/// 按前端实测内容高度校正菜单窗口尺寸，并重新贴靠光标。
///
/// 预览页的行高由字体度量决定（系统字体与显示缩放都会影响），用常量估算不可能处处精确：
/// 偏大会在窗口底部留下可点击的透明空白，偏小会把最后一行裁掉或压出滚动条。
/// 因此前端渲染完成后回传真实内容高度，这里负责夹取、设尺寸并按新高度重新定位。
pub fn fit_to_content(app: &AppHandle, logical_height: f64) -> Result<(), String> {
    let window = app
        .get_webview_window(MENU_LABEL)
        .ok_or_else(|| "菜单窗口不存在".to_string())?;
    let clamped = logical_height.clamp(MIN_MENU_HEIGHT, MAX_MENU_HEIGHT);
    let scale = window.scale_factor().unwrap_or(1.0);
    let safe_scale = if scale <= 0.0 { 1.0 } else { scale };
    let cur = window.inner_size().map_err(|e| e.to_string())?;
    let cur_logical_height = cur.height as f64 / safe_scale;
    if (cur_logical_height - clamped).abs() < 0.5 {
        return Ok(());
    }
    let width_logical = cur.width as f64 / safe_scale;
    let height_px = (clamped * safe_scale).round() as i32;
    let anchor = crate::window::caret_anchor();
    let caret = anchor.map(|a| a.rect);
    let work = monitor_work_area(&window, caret);
    let (x, y) = compute_position(caret, cur.width as i32, height_px, work);
    window
        .set_size(Size::Logical(LogicalSize::new(width_logical, clamped)))
        .map_err(|e| e.to_string())?;
    let _ = window.set_position(Position::Physical(PhysicalPosition::new(x, y)));
    verify_placement(&window, x, y);
    Ok(())
}

/// 锚点偏移（逻辑像素）。
pub const CARET_OFFSET: i32 = 4;

/// 计算菜单应出现的位置（全部为物理像素）。
///
/// `caret` 是文本插入光标的屏幕物理像素矩形，`work` 是当前显示器工作区
/// `(左, 上, 右, 下)`。菜单优先出现在插入光标正下方 `CARET_OFFSET` 处，
/// 下方放不下则翻转到上方；水平方向超出工作区时右对齐到光标并最终夹紧，
/// 保证任何贴边情况下菜单完整可见且始终紧贴光标。
pub fn compute_position(
    caret: Option<(i32, i32, i32, i32)>,
    width: i32,
    height: i32,
    work: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (work_left, work_top, work_right, work_bottom) = work;
    let work_w = (work_right - work_left).max(1);
    let work_h = (work_bottom - work_top).max(1);

    let Some((left, top, right, bottom)) = caret else {
        // 无插入符信息时居中于工作区。
        return (
            (work_left + (work_w - width) / 2).max(work_left),
            (work_top + (work_h - height) / 2).max(work_top),
        );
    };

    let mut x = left;
    let mut y = bottom + CARET_OFFSET;
    if y + height > work_bottom {
        // 下方空间不足，翻转到光标上方。
        y = top - height - CARET_OFFSET;
    }
    // 上下都不够时夹紧在工作区内（先保证完整可见）。
    if y + height > work_bottom {
        y = work_bottom - height;
    }
    if y < work_top {
        y = work_top;
    }

    if x + width > work_right {
        // 右侧放不下：右边缘对齐到光标位置。
        x = right - width;
    }
    if x < work_left {
        x = work_left;
    }
    if x + width > work_right {
        x = work_right - width;
    }
    (x, y)
}

/// 取包含插入光标的那块显示器的工作区（物理像素）。
///
/// 多显示器下必须按光标所在屏幕计算，否则副屏会用到主屏尺寸而定位错乱。
fn monitor_work_area(window: &WebviewWindow, caret: Option<(i32, i32, i32, i32)>) -> (i32, i32, i32, i32) {
    let anchor = match caret {
        Some(rect) => ((rect.0 + rect.2) / 2, (rect.1 + rect.3) / 2),
        None => crate::window::cursor_position().unwrap_or((0, 0)),
    };

    // 优先问系统要插入符所在显示器的工作区：窗口后端的显示器枚举在存在虚拟显示器
    // （远程控制 / 虚拟屏驱动）时会给出与实际桌面不一致的尺寸，导致定位换算错位。
    if let Some(work) = crate::window::work_area_for_foreground(anchor) {
        return work;
    }

    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());
    match monitor {
        Some(m) => {
            let pos = m.position();
            let size = m.size();
            let left = pos.x;
            let top = pos.y;
            (
                left,
                top,
                left + size.width as i32,
                top + size.height as i32,
            )
        }
        None => (0, 0, 1920, 1080),
    }
}

/// 显示候选菜单。
pub fn show(
    app: &AppHandle,
    candidates: &[Candidate],
    appearance: &AppearanceSettings,
    max_rows: usize,
    timeout_ms: u64,
) -> Result<(), String> {
    let window = app
        .get_webview_window(MENU_LABEL)
        .ok_or_else(|| "菜单窗口不存在".to_string())?;

    let first = candidates.first();
    let payload = serde_json::json!({
        "group_name": first.map(|c| c.group_name.clone()).unwrap_or_default(),
        "trigger": first.map(|c| c.trigger.clone()).unwrap_or_default(),
        "show_index": appearance.menu_show_index,
        "opacity": appearance.menu_opacity,
        "max_rows": max_rows.max(1),
        "items": candidates
            .iter()
            .map(|c| serde_json::json!({
                "index": c.index,
                "label": c.label,
                "desc": c.desc,
                "item_id": c.item_id,
            }))
            .collect::<Vec<_>>(),
    });
    let _ = app.emit_to(MENU_LABEL, EVENT_MENU, payload);

    // 菜单不抢焦点，避免打断目标窗口的输入焦点。
    let _ = window.set_focusable(false);

    // 定位全部按「屏幕物理像素」计算：插入符矩形来自系统 API（物理像素），
    // 菜单尺寸则用逻辑尺寸乘当前缩放，避免 125%/150% 缩放下出现偏移。
    let scale = window.scale_factor().unwrap_or(1.0);
    let anchor = crate::window::caret_anchor();
    let caret = anchor.map(|a| a.rect);
    let height_logical = menu_height(
        candidates.len().min(max_rows.max(1)),
        appearance.menu_max_height as f64,
    );
    let width_px = (appearance.menu_width as f64 * scale).round() as i32;
    let height_px = (height_logical * scale).round() as i32;
    let work = monitor_work_area(&window, caret);
    let (x, y) = compute_position(caret, width_px, height_px, work);
    crate::log(&format!(
        "[menu] 插入符={:?} 来源={} 缩放={} 菜单物理尺寸={}x{} 工作区={:?} 最终位置=({},{})",
        caret,
        anchor.map(|a| a.source).unwrap_or("none"),
        scale,
        width_px,
        height_px,
        work,
        x,
        y
    ));
    let _ = window.set_size(Size::Logical(LogicalSize::new(
        appearance.menu_width as f64,
        height_logical,
    )));
    let _ = window.set_position(Position::Physical(PhysicalPosition::new(x, y)));
    let _ = window.show();
    // show() 之后回读实际位置：窗口后端在显示时可能恢复初始位置，
    // 表现为日志坐标正确、菜单却落在窗口角落，这里按需再贴靠一次。
    verify_placement(&window, x, y);
    // 弹出或刷新即一次活动：从此刻重新计时，后续按键/悬停继续把计时推后。
    touch();
    arm_timeout(app, timeout_ms);
    Ok(())
}

/// 判断某个屏幕物理坐标是否落在候选菜单窗口范围内。
///
/// 鼠标钩子拿到的点击坐标是物理像素，窗口外框位置与尺寸同为物理像素，
/// 可直接比较，无需再换算缩放。
pub fn contains_point(app: &AppHandle, x: i32, y: i32) -> bool {
    let Some(window) = app.get_webview_window(MENU_LABEL) else {
        return false;
    };
    if !window.is_visible().unwrap_or(false) {
        return false;
    }
    let (pos, size) = match (window.outer_position(), window.outer_size()) {
        (Ok(p), Ok(s)) => (p, s),
        _ => return false,
    };
    let right = pos.x + size.width as i32;
    let bottom = pos.y + size.height as i32;
    x >= pos.x && x < right && y >= pos.y && y < bottom
}

/// 隐藏候选菜单。
pub fn hide(app: &AppHandle) {
    // 自增代数，让仍在轮询的超时守护线程立即失效。
    MENU_GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window(MENU_LABEL) {
        let _ = window.hide();
    }
    let _ = app.emit(EVENT_MENU_CLOSE, serde_json::json!({}));
}

/// 回读菜单窗口实际位置，若与期望值不符则再次贴靠。
///
/// 部分环境下窗口后端在 show() 之后会恢复初始位置（层叠位置），
/// 表现为菜单始终出现在窗口角落而日志里的计算坐标却是对的。
fn verify_placement(window: &WebviewWindow, x: i32, y: i32) {
    let mut actual = window.outer_position().ok();
    if let Some(pos) = actual {
        if (pos.x - x).abs() <= 2 && (pos.y - y).abs() <= 2 {
            return;
        }
        crate::log(&format!(
            "[menu] 位置校正 期望=({}, {}) 实际=({}, {})",
            x, y, pos.x, pos.y
        ));
    }
    let _ = window.set_position(Position::Physical(PhysicalPosition::new(x, y)));
    actual = window.outer_position().ok();
    if let Some(pos) = actual {
        crate::log(&format!("[menu] 校正后位置=({}, {})", pos.x, pos.y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_below_caret_when_space_available() {
        let (x, y) = compute_position(Some((100, 200, 102, 220)), 360, 400, (0, 0, 1920, 1080));
        assert_eq!(x, 100);
        assert_eq!(y, 224);
    }

    #[test]
    fn flips_up_when_no_space_below() {
        let (x, y) = compute_position(Some((100, 900, 102, 920)), 360, 400, (0, 0, 1920, 1080));
        assert_eq!(x, 100);
        assert_eq!(y, 496);
    }

    #[test]
    fn clamps_horizontally_inside_screen() {
        let (x, _y) = compute_position(Some((1800, 100, 1802, 120)), 360, 400, (0, 0, 1920, 1080));
        // 右边缘对齐光标后仍不越界，保证菜单完整可见。
        assert_eq!(x, 1802 - 360);
        assert!(x + 360 <= 1920);
    }

    #[test]
    fn follows_caret_on_secondary_monitor() {
        // 副屏位于主屏右侧：工作区从 x=1920 开始，负坐标屏同理可用。
        let (x, y) = compute_position(Some((2100, 300, 2102, 320)), 360, 400, (1920, 0, 3840, 1080));
        assert_eq!(x, 2100);
        assert_eq!(y, 324);
    }

    #[test]
    fn clamps_into_work_area_when_both_sides_too_small() {
        // 上下都放不下（工作区高度 300 < 菜单 400）时，夹紧到工作区顶部。
        let (x, y) = compute_position(Some((100, 200, 102, 220)), 360, 400, (0, 0, 1920, 300));
        assert_eq!(x, 100);
        assert_eq!(y, 0);
    }

    #[test]
    fn falls_back_to_center_without_caret() {
        let (x, y) = compute_position(None, 360, 400, (0, 0, 1920, 1080));
        assert_eq!(x, 780);
        assert_eq!(y, 340);
    }

    #[test]
    fn never_negative() {
        let (x, y) = compute_position(Some((-50, 0, 0, 10)), 360, 400, (0, 0, 1920, 1080));
        assert!(x >= 0 && y >= 0);
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn menu_height_follows_item_count() {
        let expect = HEADER_HEIGHT + 3.0 * ROW_HEIGHT + FOOTER_PADDING;
        assert!((menu_height(3, MAX_MENU_HEIGHT) - expect).abs() < 1e-6);
    }

    #[test]
    fn menu_height_clamps_to_bounds() {
        assert_eq!(menu_height(0, MAX_MENU_HEIGHT), MIN_MENU_HEIGHT);
        assert_eq!(menu_height(1000, MAX_MENU_HEIGHT), MAX_MENU_HEIGHT);
    }

    #[test]
    fn menu_height_respects_custom_max() {
        assert_eq!(menu_height(1000, 200.0), 200.0);
        // 上限低于下限时，仍保留下限，避免窗口高度为 0。
        assert_eq!(menu_height(1000, 10.0), MIN_MENU_HEIGHT);
    }
}
