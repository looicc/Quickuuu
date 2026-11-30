//! 文本注入模块
//!
//! 流程：校验目标窗口 → 回删已输入的触发字符 → 注入文本 → 还原剪贴板。
//! 注入优先使用剪贴板 + Ctrl+V（对长文本更快且不丢字符），失败或短文本时
//! 退化为逐字符 Unicode 注入。
//!
//! 本模块中的纯逻辑（方式选择、按键序列生成）与 Win32 调用分离，便于单元测试。

use crate::model::Settings;

/// Windows SendInput 常量（避免依赖 windows-sys 的类型推导）。
pub const KEYEVENTF_KEYUP: u32 = 0x0002;
pub const KEYEVENTF_UNICODE: u32 = 0x0004;

/// 虚拟键码。
pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_V: u16 = 0x56;

/// 注入方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectMethod {
    Clipboard,
    Keystroke,
    Auto,
}

impl InjectMethod {
    pub fn from_settings(value: &str) -> Self {
        match value {
            "clipboard" => InjectMethod::Clipboard,
            "keystroke" => InjectMethod::Keystroke,
            _ => InjectMethod::Auto,
        }
    }

    /// 与配置层（model::InjectMethod）对接。
    pub fn from_model(value: crate::model::InjectMethod) -> Self {
        match value {
            crate::model::InjectMethod::Clipboard => InjectMethod::Clipboard,
            crate::model::InjectMethod::Keystroke => InjectMethod::Keystroke,
            crate::model::InjectMethod::Auto => InjectMethod::Auto,
        }
    }
}

/// 注入请求。
#[derive(Debug, Clone)]
pub struct InjectRequest {
    /// 触发时记录的前台窗口句柄（isize 形式，便于跨线程传递）。
    pub target_hwnd: isize,
    /// 已求值完成的文本。
    pub text: String,
    /// 需要回删的触发字符数。
    pub backspaces: usize,
    /// 用户实际敲下的触发字符序列（如 "ukf"），用于核对目标文本尾部、
    /// 识别回车确认时目标编辑区额外插入的换行。
    pub typed_tail: String,
    pub method: InjectMethod,
    pub paste_delay_ms: u64,
}

/// 注入结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectOutcome {
    pub ok: bool,
    /// 实际使用的注入方式。
    pub method_used: &'static str,
    pub backspaces_done: usize,
    pub chars_injected: usize,
    pub error: Option<String>,
}

impl InjectOutcome {
    pub fn failed(err: impl Into<String>, method_used: &'static str) -> Self {
        Self {
            ok: false,
            method_used,
            backspaces_done: 0,
            chars_injected: 0,
            error: Some(err.into()),
        }
    }
}

/// 单个按键动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// 以 KEYEVENTF_UNICODE 方式输入字符。
    Unicode(char),
    /// 以虚拟键码方式输入（回车、Tab 等控制键）。
    Virtual(u16),
}

/// 文本长度阈值：不超过该长度时 Auto 走逐字符注入。
pub const AUTO_KEYSTROKE_MAX_CHARS: usize = 12;

/// 连续退格之间的间隔（毫秒）。
///
/// 同一批次无间隔连发时，目标程序常把相邻的按键事件合并/丢弃，
/// 实测表现为「3 个退格只生效 2 个」，前缀字符残留。必须逐个间隔发送。
pub const BACKSPACE_INTERVAL_MS: u64 = 45;

/// 逐字符注入之间的间隔（毫秒）。
pub const CHAR_INTERVAL_MS: u64 = 6;

/// 单次按键「按下」到「抬起」之间的保持时间（毫秒）。
pub const KEY_HOLD_MS: u64 = 8;

/// 触发键落盘后到开始回删之间的最小等待（毫秒）。
///
/// 触发键的字符由目标程序的消息循环稍后才写入编辑区，
/// 若立即回删会出现「少删一个字符」的错位，因此至少等待这么久。
pub const SETTLE_DELAY_MIN_MS: u64 = 80;

/// Auto 模式下选择实际注入方式。
pub fn choose_method(method: InjectMethod, text: &str) -> InjectMethod {
    // 本工具是纯文本扩展工具，不读写系统剪贴板。
    // 无论配置遗留何值，一律以键盘事件逐字符注入：既不会污染用户剪贴板，
    // 也不会出现"先粘贴后还原"时序错乱导致注入旧剪贴板内容的问题。
    let _ = (method, text);
    InjectMethod::Keystroke
}

/// 把待注入文本转换为按键动作序列。
///
/// 换行统一转换为 VK_RETURN（`\r\n` 合并为一个回车），Tab 转换为 VK_TAB，
/// 其余可打印字符使用 Unicode 注入。不可打印控制字符被丢弃。
pub fn text_to_actions(text: &str) -> Vec<KeyAction> {
    let mut actions = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                actions.push(KeyAction::Virtual(VK_RETURN));
            }
            '\n' => actions.push(KeyAction::Virtual(VK_RETURN)),
            '\t' => actions.push(KeyAction::Virtual(VK_TAB)),
            c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                // 其他控制字符不注入
            }
            c => actions.push(KeyAction::Unicode(c)),
        }
    }
    actions
}

/// 从 Settings 构造注入方式与延迟。
pub fn request_from_settings(
    settings: &Settings,
    target_hwnd: isize,
    text: impl Into<String>,
    backspaces: usize,
    typed_tail: impl Into<String>,
) -> InjectRequest {
    InjectRequest {
        target_hwnd,
        text: text.into(),
        backspaces,
        typed_tail: typed_tail.into(),
        method: InjectMethod::from_model(settings.behavior.inject_method),
        paste_delay_ms: settings.behavior.paste_delay_ms,
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, VIRTUAL_KEY,
    };

    /// 发送单个按键事件，返回 SendInput 实际插入的事件数（1=成功，0=被阻塞）。
    ///
    /// 所有事件都带 `dwExtraInfo = OWN_INPUT_TAG`，钩子据此排除本程序自身注入的按键。
    fn send_key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> i32 {
        unsafe {
            let mut input: INPUT = std::mem::zeroed();
            input.r#type = INPUT_KEYBOARD;
            input.Anonymous = INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk as VIRTUAL_KEY,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: crate::hook::OWN_INPUT_TAG,
                },
            };
            SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) as i32
        }
    }

    /// 发送一次「按下 + 抬起」，返回 (按下结果, 抬起结果)。
    ///
    /// 按下与抬起之间插入短暂保持时间：同一时间点连发按下/抬起时，
    /// 部分目标程序（尤其自绘编辑控件）会把它当成无效按键丢弃。
    fn send_vk(vk: u16) -> (i32, i32) {
        let down = send_key(vk, 0, 0);
        std::thread::sleep(std::time::Duration::from_millis(KEY_HOLD_MS));
        let up = send_key(vk, 0, KEYEVENTF_KEYUP);
        (down, up)
    }

    fn last_error() -> u32 {
        unsafe { windows_sys::Win32::Foundation::GetLastError() }
    }

    /// 目标窗口的类名与标题，用于诊断日志。
    pub fn window_info(hwnd: isize) -> (String, String) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowTextW};

        let mut class_buf = [0u16; 256];
        let mut title_buf = [0u16; 256];
        unsafe {
            let n = GetClassNameW(hwnd as HWND, class_buf.as_mut_ptr(), class_buf.len() as i32);
            let m = GetWindowTextW(hwnd as HWND, title_buf.as_mut_ptr(), title_buf.len() as i32);
            let class = String::from_utf16_lossy(&class_buf[..n.max(0) as usize]);
            let title = String::from_utf16_lossy(&title_buf[..m.max(0) as usize]);
            (class, title)
        }
    }

    /// 读取前台线程焦点控件的文本（标准 EDIT / RichEdit / WinForms TextBox 支持）。
    ///
    /// 用于回删前后做闭环校验：控件文本仍非空即说明有退格被目标程序丢弃。
    /// 自绘控件（如新版记事本的 RichEditD2DPT）不支持 WM_GETTEXT 时返回 None，
    /// 此时跳过校验，不影响注入本身。
    pub fn probe_focus_text() -> Option<String> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, SendMessageW,
            GUITHREADINFO, WM_GETTEXT, WM_GETTEXTLENGTH,
        };

        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return None;
            }
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(fg, &mut pid);
            if tid == 0 {
                return None;
            }
            let mut gti: GUITHREADINFO = std::mem::zeroed();
            gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
            if GetGUIThreadInfo(tid, &mut gti) == 0 || gti.hwndFocus.is_null() {
                return None;
            }
            let len = SendMessageW(gti.hwndFocus, WM_GETTEXTLENGTH, 0, 0);
            if len <= 0 {
                return Some(String::new());
            }
            let cap = (len as usize).min(1024);
            let mut buf = vec![0u16; cap + 1];
            let got = SendMessageW(
                gti.hwndFocus,
                WM_GETTEXT,
                buf.len() as usize,
                buf.as_mut_ptr() as isize,
            );
            if got <= 0 {
                return None;
            }
            Some(String::from_utf16_lossy(&buf[..got as usize]))
        }
    }

    /// 连续发送退格。
    ///
    /// 逐个发送并在两次之间插入间隔：目标程序在同一时间戳收到多个退格时
    /// 会丢失其中一部分，导致触发前缀残留。
    pub fn send_backspaces(count: usize) -> usize {
        let mut done = 0usize;
        for idx in 0..count {
            if idx > 0 {
                std::thread::sleep(std::time::Duration::from_millis(BACKSPACE_INTERVAL_MS));
            }
            let (down, up) = send_vk(VK_BACK);
            if down > 0 {
                done += 1;
            }
            crate::log(&format!(
                "[inject] 退格#{}/{} SendInput down={} up={} err={}",
                idx + 1,
                count,
                down,
                up,
                last_error()
            ));
        }
        done
    }

    /// 按退格单位从文本尾部删除若干字符，返回期望的剩余文本。
    ///
    /// 编辑控件把 `\r\n` 当作一个退格单位，孤立 `\r` / `\n` 各算一个，
    /// 因此这里也按同一规则换算，用于和实际读回的文本做严格比对。
    pub fn strip_backspace_units(text: &str, units: usize) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        let mut left = units;
        while left > 0 && !chars.is_empty() {
            let n = chars.len();
            if n >= 2 && chars[n - 2] == '\r' && chars[n - 1] == '\n' {
                chars.truncate(n - 2);
            } else {
                chars.pop();
            }
            left -= 1;
        }
        chars.into_iter().collect()
    }

    /// 判断实际文本相对期望文本是否残留触发字符，返回残留的退格单位数。
    ///
    /// 严格判定，任一条件不满足都返回 0（即不做任何补偿）：
    /// 1. 实际文本必须以期望文本为前缀，只是尾部多出内容；
    /// 2. 多出的每个字符都必须属于本次敲下的触发字符，或是换行（`\r\n` 计 1 个单位）。
    /// 只要多出的内容里出现任何无关字符，就说明目标控件行为与预期不同，此时宁可
    /// 留着触发前缀也不冒删掉用户正文的风险。
    pub fn residual_trigger_units(target: &str, current: &str, typed_tail: &str) -> usize {
        let Some(extra) = current.strip_prefix(target) else {
            return 0;
        };
        if extra.is_empty() {
            return 0;
        }
        let tail: Vec<char> = typed_tail.chars().collect();
        let mut units = 0usize;
        let mut iter = extra.chars().peekable();
        while let Some(ch) = iter.next() {
            if ch == '\r' && iter.peek() == Some(&'\n') {
                iter.next();
                units += 1;
                continue;
            }
            if ch == '\r' || ch == '\n' || tail.contains(&ch) {
                units += 1;
                continue;
            }
            return 0;
        }
        units
    }

    /// 逐字符注入，返回成功注入的动作数。
    pub fn send_actions(actions: &[KeyAction]) -> usize {
        let mut done = 0usize;
        for (idx, action) in actions.iter().enumerate() {
            if idx > 0 {
                std::thread::sleep(std::time::Duration::from_millis(CHAR_INTERVAL_MS));
            }
            match action {
                KeyAction::Unicode(ch) => {
                    let code = *ch as u32;
                    // 基本平面字符可直接用 Unicode 注入；代理对由系统处理。
                    if code <= 0xFFFF {
                        let d = send_key(0, code as u16, KEYEVENTF_UNICODE);
                        send_key(0, code as u16, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
                        if d == 0 {
                            crate::log(&format!(
                                "[inject] 字符 {:?} 注入被系统拒绝 err={}",
                                ch,
                                last_error()
                            ));
                        }
                    } else {
                        let mut buf = [0u16; 2];
                        for unit in ch.encode_utf16(&mut buf).iter() {
                            let d = send_key(0, *unit, KEYEVENTF_UNICODE);
                            send_key(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
                            if d == 0 {
                                crate::log(&format!(
                                    "[inject] 代理对 {:?} 注入被系统拒绝 err={}",
                                    ch,
                                    last_error()
                                ));
                            }
                        }
                    }
                    done += 1;
                }
                KeyAction::Virtual(vk) => {
                    let (down, _up) = send_vk(*vk);
                    if down > 0 {
                        done += 1;
                    }
                }
            }
        }
        done
    }

    /// 当前前台窗口是否与目标一致。
    pub fn foreground_is(hwnd: isize) -> bool {
        let current = unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow()
        } as isize;
        current == hwnd && hwnd != 0
    }

    /// 目标窗口所在进程是否为提权进程（提权窗口无法接收普通进程的 SendInput）。
    pub fn is_elevated_target(hwnd: isize) -> bool {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd as HWND, &mut pid);
            if pid == 0 {
                return false;
            }
            // 普通权限进程无法以 QUERY_LIMITED_INFORMATION 打开提权进程，以此判定。
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return true;
            }
            CloseHandle(process);
            false
        }
    }
}

/// 执行注入。
#[cfg(windows)]
pub fn inject(req: &InjectRequest) -> InjectOutcome {
    use platform::*;

    if req.target_hwnd == 0 {
        return InjectOutcome::failed("目标窗口句柄为空", "none");
    }

    if !foreground_is(req.target_hwnd) {
        return InjectOutcome::failed("前台窗口已变化，取消注入", "none");
    }

    if is_elevated_target(req.target_hwnd) {
        return InjectOutcome::failed("目标窗口为提权进程，无法注入", "none");
    }

    let (class, title) = window_info(req.target_hwnd);
    crate::log(&format!(
        "[inject] 开始 target=0x{:X} class={} title={} 计划回删={} 文本长度={} 延迟={}ms",
        req.target_hwnd,
        class,
        title,
        req.backspaces,
        req.text.chars().count(),
        req.paste_delay_ms
    ));

    // 等触发键的字符真正落进编辑区后再开始回删，否则会出现少删一个字符、
    // 前缀（如 ukf 中的 u）残留的错位问题。
    let settle = req.paste_delay_ms.max(SETTLE_DELAY_MIN_MS);
    std::thread::sleep(std::time::Duration::from_millis(settle));

    // 回删前记录控件文本，作为「应该删掉几个字符」的实测基准。
    let before = probe_focus_text();
    match &before {
        Some(t) => crate::log(&format!(
            "[inject] 回删前目标文本={:?} 长度={}",
            t,
            t.chars().count()
        )),
        None => crate::log("[inject] 回删前无法读取目标文本（控件不支持 WM_GETTEXT），跳过闭环校验"),
    }

    // 回车确认时，钩子放行会让目标编辑区多插入一个换行；Edit 控件把
    // CRLF 视作「一个退格单位」，若不补删就会少删一个字符、留下触发前缀 u。
    // 这里只在实测到「尾部确实是 换行 + 本次敲下的触发字符」时才补删，
    // 避免在别的编辑控件里误删用户原有字符。
    let mut plan_bs = req.backspaces;
    if let Some(before_text) = &before {
        let trimmed = before_text.trim_end_matches(['\r', '\n']);
        let newline_chars = before_text.chars().count() - trimmed.chars().count();
        if newline_chars > 0
            && !req.typed_tail.is_empty()
            && trimmed.ends_with(req.typed_tail.as_str())
        {
            // "\r\n" 算 1 个退格单位，孤立 \r / \n 各自算 1 个
            let trailing: String = before_text.chars().skip(trimmed.chars().count()).collect();
            let crlf_pairs = trailing.matches("\r\n").count();
            let lone = trailing.replace("\r\n", "").chars().count();
            let units = (crlf_pairs + lone).min(newline_chars);
            if units > 0 {
                plan_bs += units;
                crate::log(&format!(
                    "[inject] 检测到触发时插入的换行 {} 个字符（{} 个退格单位），计划回删 {} → {}",
                    newline_chars, units, req.backspaces, plan_bs
                ));
            }
        }
    }

    let mut backspaces_done = send_backspaces(plan_bs);

    // 闭环补偿（严格模式）：只有当读回来的文本确实比期望文本多出「尾部触发字符」
    // 时才补发退格，其余任何情况一律不补。
    // 之前按「回删前长度 - 实际回删数」推算应有长度并按差额补退格，
    // 在记事本这类能读到文本的应用上会因换行单位换算偏差而多删用户正文；
    // 在不支持 WM_GETTEXT 的应用上更是无法确认残留，直接补发等于盲删。
    let mut corrected = 0usize;
    let mut residual_left = 0usize;
    if let Some(before_text) = &before {
        let target = strip_backspace_units(before_text, plan_bs);
        loop {
            let Some(cur) = probe_focus_text() else {
                crate::log("[inject] 回删后无法读取目标文本，跳过闭环补偿");
                break;
            };
            residual_left = residual_trigger_units(&target, &cur, &req.typed_tail);
            if residual_left == 0 {
                crate::log(&format!(
                    "[inject] 回删校验通过 目标文本={:?} 期望={:?}",
                    cur, target
                ));
                break;
            }
            if corrected >= 8 {
                crate::log(&format!(
                    "[inject] 仍有 {} 个退格单位的触发字符残留，已达补偿上限，停止修正",
                    residual_left
                ));
                break;
            }
            crate::log(&format!(
                "[inject] 尾部残留触发字符 {} 个单位：文本={:?} → 补发 1 个退格",
                residual_left, cur
            ));
            let fix = send_backspaces(1);
            backspaces_done += fix;
            corrected += 1;
            if fix == 0 {
                crate::log("[inject] 补发退格失败，停止修正");
                break;
            }
        }
    }
    crate::log(&format!(
        "[inject] 回删完成 计划={} 实际发送={} 其中补发={} 仍残留={}",
        plan_bs, backspaces_done, corrected, residual_left
    ));

    let actions = text_to_actions(&req.text);
    let chars = send_actions(&actions);
    crate::log(&format!(
        "[inject] 注入完成 目标动作数={} 成功注入={}",
        actions.len(),
        chars
    ));
    if let Some(t) = probe_focus_text() {
        crate::log(&format!("[inject] 注入后目标文本={:?}", t));
    }
    InjectOutcome {
        ok: chars > 0 || req.text.is_empty(),
        method_used: "keystroke",
        backspaces_done,
        chars_injected: chars,
        error: None,
    }
}

/// 非 Windows 平台占位实现（仅保证编译与测试）。
#[cfg(not(windows))]
pub fn inject(req: &InjectRequest) -> InjectOutcome {
    InjectOutcome {
        ok: true,
        method_used: "noop",
        backspaces_done: req.backspaces,
        chars_injected: req.text.chars().count(),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_short_text_uses_keystroke() {
        assert_eq!(
            choose_method(InjectMethod::Auto, "短文本"),
            InjectMethod::Keystroke
        );
        assert_eq!(
            choose_method(InjectMethod::Auto, "一二三四五六七八九十十一"),
            InjectMethod::Keystroke
        );
    }

    #[test]
    fn long_text_still_uses_keystroke() {
        let long = "很长的文本".repeat(10);
        assert_eq!(choose_method(InjectMethod::Auto, &long), InjectMethod::Keystroke);
    }

    #[test]
    fn multiline_still_uses_keystroke() {
        assert_eq!(
            choose_method(InjectMethod::Auto, "a\nb"),
            InjectMethod::Keystroke
        );
    }

    #[test]
    fn clipboard_never_selected() {
        // 纯文本扩展工具：任何配置值都不会走剪贴板。
        assert_eq!(
            choose_method(InjectMethod::Clipboard, "短"),
            InjectMethod::Keystroke
        );
        assert_eq!(
            choose_method(InjectMethod::Clipboard, &"长".repeat(200)),
            InjectMethod::Keystroke
        );
    }

    #[test]
    fn newline_becomes_return_key() {
        let actions = text_to_actions("第一行\n第二行");
        assert_eq!(
            actions,
            vec![
                KeyAction::Unicode('第'),
                KeyAction::Unicode('一'),
                KeyAction::Unicode('行'),
                KeyAction::Virtual(VK_RETURN),
                KeyAction::Unicode('第'),
                KeyAction::Unicode('二'),
                KeyAction::Unicode('行'),
            ]
        );
    }

    #[test]
    fn crlf_merged_into_single_return() {
        let actions = text_to_actions("a\r\nb");
        assert_eq!(
            actions,
            vec![
                KeyAction::Unicode('a'),
                KeyAction::Virtual(VK_RETURN),
                KeyAction::Unicode('b'),
            ]
        );
    }

    #[test]
    fn tab_and_control_chars() {
        let actions = text_to_actions("a\tb\u{7}c");
        assert_eq!(
            actions,
            vec![
                KeyAction::Unicode('a'),
                KeyAction::Virtual(VK_TAB),
                KeyAction::Unicode('b'),
                KeyAction::Unicode('c'),
            ]
        );
    }

    #[test]
    fn empty_text_gives_no_actions() {
        assert!(text_to_actions("").is_empty());
    }
}
