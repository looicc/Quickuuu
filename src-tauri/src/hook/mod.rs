//! 全局键盘钩子
//!
//! 使用 WH_KEYBOARD_LL + WH_MOUSE_LL，钩子线程唯一持有句柄，回调中只做三件事：
//! 1. 过滤 `LLKHF_INJECTED` 事件；
//! 2. 把事件投递到无锁通道；
//! 3. 调用 `CallNextHookEx`。
//!
//! 回调内有 300ms 预算，连续超时则静默摘除钩子，避免拖慢系统输入。

use crate::matcher::{menu_capture_active, KeyEvent};
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

/// 钩子事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookEvent {
    Key {
        vk: u32,
        scan_code: u32,
        is_down: bool,
        /// 已过滤为 false，保留字段便于诊断。
        injected: bool,
        /// 该按键已被钩子吞掉，不会落进前台程序。
        swallowed: bool,
        timestamp_ms: u64,
    },
    /// 鼠标点击（左/右/中键按下），坐标为屏幕物理像素。
    MouseClick { x: i32, y: i32, timestamp_ms: u64 },
}

/// 钩子状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    Stopped,
    Running,
    /// 因回调持续超时被自动摘除。
    Suspended,
}

impl std::fmt::Display for HookState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            HookState::Stopped => "stopped",
            HookState::Running => "running",
            HookState::Suspended => "suspended",
        };
        write!(f, "{}", text)
    }
}

static EVENT_TX: Mutex<Option<Sender<HookEvent>>> = Mutex::new(None);
static HOOK_KEYBOARD: AtomicIsize = AtomicIsize::new(0);
static HOOK_MOUSE: AtomicIsize = AtomicIsize::new(0);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static CONSECUTIVE_TIMEOUTS: AtomicUsize = AtomicUsize::new(0);

/// 单次回调耗时上限（毫秒）。
pub const CALLBACK_BUDGET_MS: u128 = 300;
/// 连续超时达到该次数即摘除钩子。
pub const MAX_CONSECUTIVE_TIMEOUTS: usize = 3;

pub fn state() -> HookState {
    if !RUNNING.load(Ordering::SeqCst) {
        return HookState::Stopped;
    }
    if HOOK_KEYBOARD.load(Ordering::SeqCst) == 0 {
        return HookState::Suspended;
    }
    HookState::Running
}

/// 当前毫秒时间戳（Unix epoch，单调性由系统保证）。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 调试构建下放行注入事件的环境变量名。
///
/// 置为 `1` 时，自动化工具（脚本模拟键盘）产生的 SendInput 事件会像真实按键
/// 一样参与触发匹配，从而可以用真实注入链路端到端复现触发流程。
/// 发布构建恒为关闭，避免真实用户的输入法/宏工具误触发。
pub const ENV_ALLOW_INJECTED: &str = "QK_ALLOW_INJECTED";

/// 本进程自身注入事件的标记值，写入 `KEYBDINPUT.dwExtraInfo`。
///
/// 放行注入事件后必须把「本程序自己发出的按键」排除，否则注入的文本会被
/// 当成新的触发字符再次参与匹配，形成自我触发。
pub const OWN_INPUT_TAG: usize = 0x5155_4B55;

/// 是否允许注入事件参与匹配（仅调试构建有效）。
pub fn allow_injected() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var(ENV_ALLOW_INJECTED)
            .map(|v| v.trim() == "1")
            .unwrap_or(false)
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// 判断按键事件是否应参与触发匹配。
///
/// 按下事件才参与；注入事件默认过滤，仅当放行开关开启时例外。
pub fn should_dispatch_key(is_down: bool, injected: bool) -> bool {
    is_down && (!injected || allow_injected())
}

/// 菜单打开期间需要被钩子接管的按键（吞掉，不交给前台程序）。
///
/// 只包含菜单自身会消费的键：上下方向键移动高亮、回车确认、Esc 取消、
/// 退格修正过滤串，以及字母/数字过滤字符。其余按键（Tab、F1、空格、
/// 组合键等）一律放行，避免抢走前台程序的正常输入。
pub fn is_menu_capture_key(vk: u32) -> bool {
    matches!(vk, VK_ESCAPE | VK_RETURN | VK_BACK | VK_UP | VK_DOWN) || vk_to_char(vk).is_some()
}

/// 是否应当吞掉该按键（菜单打开期间的选择性接管）。
///
/// 两个条件同时满足才吞：菜单正处于接管状态；按键属于菜单消费集合。
/// 带 Ctrl/Alt/Win 的组合键一律放行——用户此时多半是想对前台程序做
/// 复制、切换等操作，代码里也会因此直接取消触发流程。
pub fn should_swallow_key(vk: u32) -> bool {
    if !menu_capture_active() {
        return false;
    }
    if !is_menu_capture_key(vk) {
        return false;
    }
    if modifier_down(VK_CONTROL)
        || modifier_down(VK_MENU)
        || modifier_down(VK_LWIN)
        || modifier_down(VK_RWIN)
    {
        return false;
    }
    // 菜单仍在接管按键：本次按键即一次用户活动，把空闲超时计时归零。
    crate::menu::touch();
    true
}

/// 把钩子事件转换为匹配事件。
pub fn to_key_event(ev: &HookEvent) -> Option<KeyEvent> {
    match ev {
        HookEvent::Key {
            vk,
            is_down,
            injected,
            swallowed,
            timestamp_ms,
            ..
        } => {
            if !should_dispatch_key(*is_down, *injected) {
                return None;
            }
            Some(KeyEvent {
                vk: *vk,
                ch: vk_to_char(*vk),
                ctrl: modifier_down(VK_CONTROL),
                alt: modifier_down(VK_MENU),
                win: modifier_down(VK_LWIN) || modifier_down(VK_RWIN),
                timestamp_ms: *timestamp_ms,
                // 放行注入事件时，下游应把它当作真实按键处理，
                // 否则状态机会在 feed 阶段因为 injected 标记直接丢弃。
                injected: *injected && !allow_injected(),
                swallowed: *swallowed,
            })
        }
        HookEvent::MouseClick { .. } => None,
    }
}

/// 虚拟键码 → 可参与触发的字符（统一小写字母/数字）。
///
/// 触发字符只允许 `[a-z0-9]`，因此无需处理 Shift/符号/键盘布局差异；
/// 小键盘数字一并映射到数字字符。
pub fn vk_to_char(vk: u32) -> Option<char> {
    match vk {
        0x30..=0x39 => char::from_u32(vk),
        0x41..=0x5A => char::from_u32(vk + 0x20),
        0x60..=0x69 => char::from_u32(vk - 0x60 + 0x30),
        _ => None,
    }
}

/// 虚拟键码：左 Ctrl。
const VK_CONTROL: i32 = 0x11;
/// 虚拟键码：Alt（菜单键）。
const VK_MENU: i32 = 0x12;
/// 虚拟键码：左 Win。
const VK_LWIN: i32 = 0x5B;
/// 虚拟键码：右 Win。
const VK_RWIN: i32 = 0x5C;

/// 虚拟键码：Esc。
const VK_ESCAPE: u32 = 0x1B;
/// 虚拟键码：回车（含小键盘回车）。
const VK_RETURN: u32 = 0x0D;
/// 虚拟键码：退格。
const VK_BACK: u32 = 0x08;
/// 虚拟键码：上方向键。
const VK_UP: u32 = 0x26;
/// 虚拟键码：下方向键。
const VK_DOWN: u32 = 0x28;

/// 查询修饰键当前是否按下。
///
/// 钩子回调只携带被按下的键本身，不带修饰键状态；
/// 事件进入匹配线程时用 `GetAsyncKeyState` 复读一次，用于识别组合键输入。
#[cfg(windows)]
fn modifier_down(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

#[cfg(not(windows))]
fn modifier_down(_vk: i32) -> bool {
    false
}

fn post(ev: HookEvent) {
    if let Ok(guard) = EVENT_TX.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(ev);
        }
    }
}

/// 安装钩子并启动钩子线程，返回事件接收端。
#[cfg(windows)]
pub fn start() -> Result<Receiver<HookEvent>, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, TranslateMessage, MSG,
    };

    if RUNNING.load(Ordering::SeqCst) {
        return Err("钩子已处于运行状态".to_string());
    }

    let (tx, rx) = unbounded();
    if let Ok(mut guard) = EVENT_TX.lock() {
        *guard = Some(tx);
    }

    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    std::thread::Builder::new()
        .name("quickuuu-hook".to_string())
        .spawn(move || unsafe {
            use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows_sys::Win32::System::Threading::GetCurrentThreadId;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                SetWindowsHookExW, WH_KEYBOARD_LL, WH_MOUSE_LL,
            };

            HOOK_THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
            let hmod = GetModuleHandleW(std::ptr::null());
            let keyboard_hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
            if keyboard_hook.is_null() {
                let _ = ready_tx.send(Err("SetWindowsHookExW(WH_KEYBOARD_LL) 失败".to_string()));
                return;
            }
            HOOK_KEYBOARD.store(keyboard_hook as isize, Ordering::SeqCst);

            let mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
            if !mouse_hook.is_null() {
                HOOK_MOUSE.store(mouse_hook as isize, Ordering::SeqCst);
            }

            RUNNING.store(true, Ordering::SeqCst);
            CONSECUTIVE_TIMEOUTS.store(0, Ordering::SeqCst);
            let _ = ready_tx.send(Ok(()));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .map_err(|e| format!("创建钩子线程失败：{}", e))?;

    match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(())) => Ok(rx),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("钩子安装超时".to_string()),
    }
}

#[cfg(not(windows))]
pub fn start() -> Result<Receiver<HookEvent>, String> {
    let (tx, rx) = unbounded();
    if let Ok(mut guard) = EVENT_TX.lock() {
        *guard = Some(tx);
    }
    Ok(rx)
}

/// 卸载钩子并结束钩子线程。
#[cfg(windows)]
pub fn stop() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PostThreadMessageW, UnhookWindowsHookEx, WM_QUIT,
    };

    let thread_id = HOOK_THREAD_ID.swap(0, Ordering::SeqCst);
    let keyboard_hook = HOOK_KEYBOARD.swap(0, Ordering::SeqCst);
    let mouse_hook = HOOK_MOUSE.swap(0, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);

    unsafe {
        if keyboard_hook != 0 {
            UnhookWindowsHookEx(keyboard_hook as _);
        }
        if mouse_hook != 0 {
            UnhookWindowsHookEx(mouse_hook as _);
        }
        if thread_id != 0 {
            PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
        }
    }

    if let Ok(mut guard) = EVENT_TX.lock() {
        *guard = None;
    }
}

#[cfg(not(windows))]
pub fn stop() {
    RUNNING.store(false, Ordering::SeqCst);
    if let Ok(mut guard) = EVENT_TX.lock() {
        *guard = None;
    }
}

#[cfg(windows)]
fn record_callback_duration(elapsed_ms: u128) {
    if elapsed_ms > CALLBACK_BUDGET_MS {
        let count = CONSECUTIVE_TIMEOUTS.fetch_add(1, Ordering::SeqCst) + 1;
        if count >= MAX_CONSECUTIVE_TIMEOUTS {
            // 连续超时：静默摘除钩子，避免拖慢全局输入。
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx;
                let hook = HOOK_KEYBOARD.swap(0, Ordering::SeqCst);
                if hook != 0 {
                    UnhookWindowsHookEx(hook as _);
                }
            }
        }
    } else {
        CONSECUTIVE_TIMEOUTS.store(0, Ordering::SeqCst);
    }
}

#[cfg(windows)]
unsafe extern "system" fn keyboard_proc(
    code: i32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    let started = std::time::Instant::now();

    if code == HC_ACTION as i32 && lparam != 0 {
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        let injected = info.flags & LLKHF_INJECTED != 0;
        // 本程序注入的按键带专属标记，永远不参与匹配（放行注入事件时也必须排除）。
        let own = info.dwExtraInfo == OWN_INPUT_TAG;
        let message = wparam as u32;
        let is_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;

        // 菜单打开期间接管导航键与过滤字符：吞掉后前台程序收不到，
        // 否则会出现 ↑↓ 挪动文本光标、过滤字母插进正文、退格误删用户内容。
        // 抬起事件同样吞掉，避免部分程序按 keyup 触发行为。
        let swallow = !own && should_swallow_key(info.vkCode);

        if !own && should_dispatch_key(is_down, injected) {
            post(HookEvent::Key {
                vk: info.vkCode,
                scan_code: info.scanCode,
                is_down,
                injected,
                swallowed: swallow,
                timestamp_ms: now_ms(),
            });
        }

        if swallow {
            record_callback_duration(started.elapsed().as_millis());
            return 1;
        }
    }

    record_callback_duration(started.elapsed().as_millis());
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

#[cfg(windows)]
unsafe extern "system" fn mouse_proc(
    code: i32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, MSLLHOOKSTRUCT, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
    };

    let started = std::time::Instant::now();

    if code == HC_ACTION as i32 {
        let message = wparam as u32;
        if message == WM_LBUTTONDOWN || message == WM_RBUTTONDOWN || message == WM_MBUTTONDOWN {
            let info = &*(lparam as *const MSLLHOOKSTRUCT);
            post(HookEvent::MouseClick {
                x: info.pt.x,
                y: info.pt.y,
                timestamp_ms: now_ms(),
            });
        }
    }

    record_callback_duration(started.elapsed().as_millis());
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_keydown_physical_events_dispatched() {
        assert!(should_dispatch_key(true, false));
        assert!(!should_dispatch_key(true, true));
        assert!(!should_dispatch_key(false, false));
    }

    #[test]
    fn key_event_conversion_keeps_timestamp() {
        let ev = HookEvent::Key {
            vk: 0x55,
            scan_code: 0x16,
            is_down: true,
            injected: false,
            swallowed: false,
            timestamp_ms: 12345,
        };
        let ke = to_key_event(&ev).expect("应转换为按键事件");
        assert_eq!(ke.vk, 0x55);
        assert_eq!(ke.timestamp_ms, 12345);
        assert!(!ke.injected);
    }

    #[test]
    fn injected_key_not_converted() {
        let ev = HookEvent::Key {
            vk: 0x55,
            scan_code: 0x16,
            is_down: true,
            injected: true,
            swallowed: false,
            timestamp_ms: 1,
        };
        assert!(to_key_event(&ev).is_none());
    }

    #[test]
    fn mouse_click_not_converted_to_key() {
        assert!(to_key_event(&HookEvent::MouseClick { x: 0, y: 0, timestamp_ms: 1 }).is_none());
    }

    #[test]
    fn initial_state_is_stopped() {
        assert_eq!(state(), HookState::Stopped);
    }

    #[test]
    fn now_ms_is_non_zero() {
        assert!(now_ms() > 0);
    }

    #[test]
    fn vk_maps_to_lowercase_letters() {
        assert_eq!(vk_to_char(0x41), Some('a'));
        assert_eq!(vk_to_char(0x55), Some('u'));
        assert_eq!(vk_to_char(0x5A), Some('z'));
    }

    #[test]
    fn vk_maps_digits_including_numpad() {
        assert_eq!(vk_to_char(0x30), Some('0'));
        assert_eq!(vk_to_char(0x39), Some('9'));
        assert_eq!(vk_to_char(0x61), Some('1'));
        assert_eq!(vk_to_char(0x69), Some('9'));
    }

    #[test]
    fn non_trigger_keys_have_no_char() {
        assert_eq!(vk_to_char(0x1B), None);
        assert_eq!(vk_to_char(0x25), None);
        assert_eq!(vk_to_char(0x0D), None);
    }

    #[test]
    fn key_event_carries_char() {
        let ev = HookEvent::Key {
            vk: 0x55,
            scan_code: 0x16,
            is_down: true,
            injected: false,
            swallowed: false,
            timestamp_ms: 5,
        };
        assert_eq!(to_key_event(&ev).unwrap().ch, Some('u'));
    }
}
