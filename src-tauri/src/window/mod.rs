//! 前台窗口信息与过滤
//!
//! 只在需要时读取，不缓存 hwnd 之外的进程/类名结果。

/// 前台窗口快照。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForegroundInfo {
    pub hwnd: isize,
    pub process_name: String,
    pub class_name: String,
    pub title: String,
}

/// 过滤模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeMode {
    All,
    Include,
    Exclude,
}

impl ScopeMode {
    pub fn from_settings(value: &str) -> Self {
        match value {
            "include" => ScopeMode::Include,
            "exclude" => ScopeMode::Exclude,
            _ => ScopeMode::All,
        }
    }
}

impl From<crate::model::ScopeMode> for ScopeMode {
    fn from(value: crate::model::ScopeMode) -> Self {
        match value {
            crate::model::ScopeMode::All => ScopeMode::All,
            crate::model::ScopeMode::Include => ScopeMode::Include,
            crate::model::ScopeMode::Exclude => ScopeMode::Exclude,
        }
    }
}

/// 判断前台窗口是否参与触发。
///
/// `own_window` 为 true 时说明前台是本程序自身的窗口（主界面/菜单），不参与触发。
pub fn is_scope_allowed(
    mode: ScopeMode,
    process_list: &[String],
    process_name: &str,
    own_window: bool,
) -> bool {
    if own_window {
        return false;
    }
    let target = process_name.to_lowercase();
    let matched = process_list
        .iter()
        .any(|p| p.to_lowercase() == target);
    match mode {
        ScopeMode::All => true,
        ScopeMode::Include => matched,
        ScopeMode::Exclude => !matched,
    }
}

#[cfg(windows)]
pub fn foreground() -> Option<ForegroundInfo> {
    use windows_sys::Win32::Foundation::{CloseHandle, MAX_PATH};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);

        let mut class_buf = [0u16; 256];
        let class_len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };

        let mut title_buf = [0u16; 512];
        let title_len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
        let title = if title_len > 0 {
            String::from_utf16_lossy(&title_buf[..title_len as usize])
        } else {
            String::new()
        };

        let mut process_name = String::new();
        if pid != 0 {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !process.is_null() {
                let mut path_buf = [0u16; MAX_PATH as usize];
                let mut size = path_buf.len() as u32;
                let ok = QueryFullProcessImageNameW(
                    process,
                    0,
                    path_buf.as_mut_ptr(),
                    &mut size,
                );
                if ok != 0 {
                    let full = String::from_utf16_lossy(&path_buf[..size as usize]);
                    process_name = full
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or(&full)
                        .to_string();
                }
                CloseHandle(process);
            }
        }

        Some(ForegroundInfo {
            hwnd: hwnd as isize,
            process_name,
            class_name,
            title,
        })
    }
}

#[cfg(not(windows))]
pub fn foreground() -> Option<ForegroundInfo> {
    None
}

/// 插入符锚点：屏幕物理像素矩形（左/上/右/下）+ 取值来源（写日志便于核对）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaretAnchor {
    pub rect: (i32, i32, i32, i32),
    pub source: &'static str,
}

/// 系统插入符矩形（屏幕物理像素，左/上/右/下）。无插入符时返回 None。
#[cfg(windows)]
pub fn caret_rect() -> Option<(i32, i32, i32, i32)> {
    caret_anchor().map(|a| a.rect)
}

/// 取前台窗口真实文本插入光标位置（屏幕物理像素）。
///
/// 取值顺序（逐级降级，全部失败才返回 None）：
/// 1. `GetGUIThreadInfo(前台线程)` 的 `rcCaret` + `ClientToScreen`：绝大多数
///    原生编辑控件（记事本 RichEdit、Win32 EDIT、WinForms TextBox、浏览器）
///    走这条路；
/// 2. `AttachThreadInput` + `GetCaretPos` + `ClientToScreen`：部分控件只暴露
///    线程局部插入符位置；
/// 3. 前台窗口客户区原点：都无法取得时也不回退到屏幕角落，至少贴近窗口。
///
/// 注意：`GetGUIThreadInfo` 的 idThread 传 0 表示「当前线程」，而不是前台线程，
/// 旧实现因此永远拿不到插入符（菜单只能落到默认位置，表现为离光标很远）。
#[cfg(windows)]
pub fn caret_anchor() -> Option<CaretAnchor> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCaretPos, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
        GUITHREADINFO,
    };

    const FALLBACK_CARET_H: i32 = 20;
    const CARET_W: i32 = 1;
    const WINDOW_TOLERANCE: i32 = 4;

    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return None;
        }

        // 前台窗口矩形用于校验候选插入符是否可信：现代应用中 GetGUIThreadInfo 常返回
        // 客户区原点或陈旧坐标，直接采用会让菜单跑到窗口角落，必须先过滤再回退。
        let win_rect = foreground_window_rect();
        let inside_window = |rect: (i32, i32, i32, i32)| -> bool {
            let Some((wl, wt, wr, wb)) = win_rect else {
                return true;
            };
            let cx = rect.0 + (rect.2 - rect.0).max(0) / 2;
            let cy = rect.1 + (rect.3 - rect.1).max(0) / 2;
            cx >= wl - WINDOW_TOLERANCE
                && cx <= wr + WINDOW_TOLERANCE
                && cy >= wt - WINDOW_TOLERANCE
                && cy <= wb + WINDOW_TOLERANCE
        };

        // 1. GUI 线程信息中的插入符矩形（最可信来源）。
        let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        if fg_tid != 0 {
            let mut info: GUITHREADINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
            if GetGUIThreadInfo(fg_tid, &mut info) != 0 && !info.hwndCaret.is_null() {
                let target = info.hwndCaret;
                let mut origin = POINT {
                    x: info.rcCaret.left,
                    y: info.rcCaret.top,
                };
                if ClientToScreen(target, &mut origin) != 0 {
                    let width = (info.rcCaret.right - info.rcCaret.left).max(CARET_W);
                    let height = (info.rcCaret.bottom - info.rcCaret.top).max(FALLBACK_CARET_H);
                    let rect = (origin.x, origin.y, origin.x + width, origin.y + height);
                    if inside_window(rect) {
                        return Some(CaretAnchor {
                            rect,
                            source: "gui_thread_info",
                        });
                    }
                }
            }
        }

        // 2. 附着前台线程后读取插入符（部分自绘控件只在附着线程内可读）。
        let mut pt = POINT { x: 0, y: 0 };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        let got_caret = GetCaretPos(&mut pt) != 0;
        if attached {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }
        // 无焦点编辑控件时 GetCaretPos 返回 (0,0)，换算后即窗口客户区原点，
        // 直接采用会让菜单贴到窗口角落，这里视为无效值继续降级。
        if got_caret && (pt.x != 0 || pt.y != 0) {
            let mut origin = POINT { x: pt.x, y: pt.y };
            if ClientToScreen(fg, &mut origin) != 0 {
                let rect = (
                    origin.x,
                    origin.y,
                    origin.x + CARET_W,
                    origin.y + FALLBACK_CARET_H,
                );
                if inside_window(rect) {
                    return Some(CaretAnchor {
                        rect,
                        source: "caret_pos",
                    });
                }
            }
        }

        // 3. 鼠标位置兜底：至少让菜单出现在用户当前操作点附近，而不是窗口角落。
        let mut mp = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut mp) != 0 && (mp.x != 0 || mp.y != 0) {
            let rect = (
                mp.x,
                mp.y,
                mp.x + CARET_W,
                mp.y + FALLBACK_CARET_H,
            );
            if inside_window(rect) {
                return Some(CaretAnchor {
                    rect,
                    source: "cursor",
                });
            }
        }

        // 4. 最后一层：前台窗口客户区左上角，保证菜单不会跑到屏幕外。
        let mut origin = POINT { x: 0, y: 0 };
        if ClientToScreen(fg, &mut origin) != 0 {
            return Some(CaretAnchor {
                rect: (
                    origin.x + 8,
                    origin.y + 8,
                    origin.x + 8 + CARET_W,
                    origin.y + 8 + FALLBACK_CARET_H,
                ),
                source: "window_client",
            });
        }

        None
    }
}

#[cfg(not(windows))]
pub fn caret_anchor() -> Option<CaretAnchor> {
    None
}

/// 前台窗口的屏幕矩形（物理像素）。
#[cfg(windows)]
pub fn foreground_window_rect() -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return None;
        }
        Some((rect.left, rect.top, rect.right, rect.bottom))
    }
}

/// 当前鼠标位置（物理像素）。
#[cfg(windows)]
pub fn cursor_position() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) == 0 {
            return None;
        }
        Some((pt.x, pt.y))
    }
}

/// 取前台窗口所在显示器的工作区（物理像素）。
///
/// 直接问系统而不是依赖窗口后端的显示器枚举：本机存在虚拟显示器
/// （向日葵 / GameViewer 虚拟屏）时，枚举结果可能与用户实际看到的桌面不一致，
/// 导致菜单位置按错误的屏幕尺寸换算而错位。
#[cfg(windows)]
pub fn work_area_for_foreground(anchor: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    const MONITOR_DEFAULTTONEAREST: u32 = 2;

    unsafe {
        let fg = GetForegroundWindow();
        let hmon = if !fg.is_null() {
            MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromPoint(
                POINT {
                    x: anchor.0,
                    y: anchor.1,
                },
                MONITOR_DEFAULTTONEAREST,
            )
        };
        if hmon.is_null() {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut info) == 0 {
            return None;
        }
        Some((
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        ))
    }
}

#[cfg(not(windows))]
pub fn foreground_window_rect() -> Option<(i32, i32, i32, i32)> {
    None
}

#[cfg(not(windows))]
pub fn cursor_position() -> Option<(i32, i32)> {
    None
}

#[cfg(not(windows))]
pub fn work_area_for_foreground(_anchor: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_window_never_allowed() {
        assert!(!is_scope_allowed(ScopeMode::All, &[], "Quickuuu.exe", true));
    }

    #[test]
    fn all_mode_allows_everything_else() {
        assert!(is_scope_allowed(ScopeMode::All, &[], "notepad.exe", false));
    }

    #[test]
    fn include_mode_requires_match() {
        let list = vec!["WINWORD.EXE".to_string()];
        assert!(is_scope_allowed(ScopeMode::Include, &list, "winword.exe", false));
        assert!(!is_scope_allowed(ScopeMode::Include, &list, "notepad.exe", false));
    }

    #[test]
    fn exclude_mode_blocks_match() {
        let list = vec!["game.exe".to_string()];
        assert!(!is_scope_allowed(ScopeMode::Exclude, &list, "Game.exe", false));
        assert!(is_scope_allowed(ScopeMode::Exclude, &list, "notepad.exe", false));
    }
}
