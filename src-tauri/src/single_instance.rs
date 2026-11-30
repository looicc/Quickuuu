//! 单实例守卫。
//!
//! 机制：进程启动时先尝试创建一个会话级命名互斥体
//! `Local\Quickuuu.SingleInstance.v1`。
//! - 创建成功（首个实例）：继续初始化，并起一个后台线程等待命名事件
//!   `Local\Quickuuu.Activate.v1`，收到信号即把自己的主窗口唤起并前置。
//! - 创建失败（已有实例在跑）：向命名事件 SetEvent 一次，让已有实例前置窗口，
//!   同时调用 `AllowSetForegroundWindow(ASFW_ANY)` 把前台权限让渡给它，随后本进程退出。
//!
//! 之所以用「命名互斥体 + 命名事件」而不是进程枚举：互斥体存活期与进程严格绑定，
//! 进程被强杀（任务管理器结束进程）时内核自动释放，不会留下需要清理的陈旧锁文件。

#[cfg(windows)]
pub use win::spawn_activation_watcher;
#[cfg(windows)]
pub use win::try_acquire;

#[cfg(not(windows))]
pub use stub::spawn_activation_watcher;
#[cfg(not(windows))]
pub use stub::try_acquire;

#[cfg(not(windows))]
mod stub {
    /// 非 Windows 平台不做单实例限制，直接视为首个实例。
    pub fn try_acquire() -> bool {
        true
    }

    /// 非 Windows 平台无唤起通道，注册空实现以保持调用方无需条件编译。
    pub fn spawn_activation_watcher<F: Fn() + Send + 'static>(_on_activate: F) {}
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::OnceLock;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    /// 会话级单实例互斥体名（Local\ 前缀：同一登录会话内唯一，不跨用户冲突）。
    pub const MUTEX_NAME: &str = r"Local\Quickuuu.SingleInstance.v1";
    /// 唤起事件名。
    pub const EVENT_NAME: &str = r"Local\Quickuuu.Activate.v1";

    /// 句柄包装：HANDLE 是裸指针，默认不满足 Send/Sync，而它只是内核对象编号，
    /// 跨线程传递是安全的，这里显式声明。
    #[derive(Clone, Copy)]
    struct SendHandle(usize);
    impl SendHandle {
        /// 取回可用于 Win32 调用的句柄值。
        fn handle(self) -> HANDLE {
            self.0 as HANDLE
        }
    }
    // SAFETY: HANDLE 为内核对象句柄编号，可在任意线程使用；关闭时机由本模块统一控制。
    unsafe impl Send for SendHandle {}
    // SAFETY: 同上，多线程仅做只读传递与等待，不做并发释放。
    unsafe impl Sync for SendHandle {}

    /// 首个实例持有的互斥体句柄（以 usize 存放，进程生命周期内不关闭）。
    static MUTEX_RAW: AtomicUsize = AtomicUsize::new(0);
    /// 唤起事件句柄。
    static EVENT_HANDLE: OnceLock<SendHandle> = OnceLock::new();

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    /// 创建命名互斥体，返回 (句柄, 是否本次新建)。句柄为空表示创建失败。
    fn create_named_mutex(name: &str) -> (HANDLE, bool) {
        let name_w = wide(name);
        // SAFETY: 入参为合法的以 NUL 结尾的宽字符串指针，安全属性传空表示不可被子进程继承。
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name_w.as_ptr()) };
        if handle.is_null() {
            return (std::ptr::null_mut(), false);
        }
        // SAFETY: 纯读取当前线程的 last error，无前置条件。
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        (handle, !already)
    }

    /// 取（必要时创建）命名事件句柄；空句柄表示失败。
    fn open_event(name: &str) -> HANDLE {
        let name_w = wide(name);
        // SAFETY: 同上，入参为合法宽字符串指针。
        unsafe { CreateEventW(std::ptr::null(), 0, 0, name_w.as_ptr()) }
    }

    /// 尝试成为首个实例。返回 false 表示已有实例在运行，本进程应立即退出。
    pub fn try_acquire() -> bool {
        let (handle, is_first) = create_named_mutex(MUTEX_NAME);
        if handle.is_null() {
            // 极端情况下（句柄耗尽等）拿不到互斥体，优先保证软件可用，放行。
            return true;
        }
        if is_first {
            MUTEX_RAW.store(handle as usize, Ordering::SeqCst);
            // 首个实例同时把唤起事件建好，供后续实例 SetEvent 使用。
            let ev = open_event(EVENT_NAME);
            if !ev.is_null() {
                EVENT_HANDLE.set(SendHandle(ev as usize)).ok();
            }
            true
        } else {
            // SAFETY: 句柄由 CreateMutexW 创建且尚未使用，关闭安全。
            unsafe { CloseHandle(handle) };
            signal_existing_instance();
            false
        }
    }

    /// 通知已有实例前置窗口：先让渡前台权限，再 SetEvent。
    fn signal_existing_instance() {
        // 让已有实例有权把窗口拉到前台，否则 Windows 只会在任务栏闪烁。
        // SAFETY: 纯 Win32 调用，无指针参数。
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };

        // 已有实例可能正处在启动过程中，事件尚未建好，做短时重试（总计约 1.5s）。
        for i in 0..30 {
            let ev = open_event(EVENT_NAME);
            if !ev.is_null() {
                // SAFETY: ev 为有效事件句柄。
                let ok = unsafe { SetEvent(ev) } != 0;
                // SAFETY: 句柄用完即关。
                unsafe { CloseHandle(ev) };
                if ok {
                    crate::log(&format!(
                        "[single-instance] 已通知已有实例前置窗口（重试 {} 次）",
                        i
                    ));
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        crate::log("[single-instance] 通知已有实例失败：唤起事件不可用");
    }

    /// 起后台线程等待唤起事件，收到信号后执行回调（由调用方负责唤起窗口）。
    pub fn spawn_activation_watcher<F: Fn() + Send + 'static>(on_activate: F) {
        let Some(ev) = EVENT_HANDLE.get().copied() else {
            crate::log("[single-instance] 唤起事件不可用，跳过后台等待线程");
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("quickuuu-activate".to_string())
            .spawn(move || loop {
                // SAFETY: ev 为进程生命周期内长期有效的事件句柄。
                let rc = unsafe { WaitForSingleObject(ev.handle(), INFINITE) };
                if rc == WAIT_OBJECT_0 {
                    crate::log("[single-instance] 收到唤起信号，准备前置主窗口");
                    on_activate();
                } else {
                    crate::log(&format!("[single-instance] 等待唤起事件异常：{}", rc));
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
        if let Err(e) = spawned {
            crate::log(&format!("[single-instance] 唤起线程创建失败：{}", e));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn second_mutex_creation_reports_already_exists() {
            let name = r"Local\Quickuuu.SingleInstance.test.mutex";
            let (h1, first1) = create_named_mutex(name);
            assert!(!h1.is_null(), "首次创建命名互斥体应成功");
            assert!(first1, "首次创建不应命中 ERROR_ALREADY_EXISTS");

            let (h2, first2) = create_named_mutex(name);
            assert!(!h2.is_null(), "重复创建同名互斥体仍返回有效句柄");
            assert!(!first2, "同名互斥体二次创建应命中 ERROR_ALREADY_EXISTS");

            let (h3, first3) = create_named_mutex(r"Local\Quickuuu.SingleInstance.test.other");
            assert!(first3, "不同名字的互斥体互不影响");
            assert!(!h3.is_null());

            // SAFETY: 三个句柄均由 CreateMutexW 创建且不再使用。
            unsafe {
                CloseHandle(h1);
                CloseHandle(h2);
                CloseHandle(h3);
            }
        }

        #[test]
        fn event_can_be_signaled_and_waited() {
            let name = r"Local\Quickuuu.Activate.test.event";
            let ev = open_event(name);
            assert!(!ev.is_null());
            // SAFETY: 有效事件句柄，使用后关闭。
            unsafe {
                assert_ne!(SetEvent(ev), 0);
                assert_eq!(WaitForSingleObject(ev, 1000), WAIT_OBJECT_0);
                CloseHandle(ev);
            }
        }
    }
}
