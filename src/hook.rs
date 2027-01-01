//! 全局低级输入钩子（WH_KEYBOARD_LL + WH_MOUSE_LL）。
//!
//! - 独立线程安装钩子并跑消息循环，主线程只通过共享状态与 PostMessage 与其交互。
//! - 捕获模式下把下一个按键/鼠标键（含左/右键）上报给主窗口做校验与提示。
//! - 启停热键 / 急停键命中时吞掉事件，避免泄漏给前台程序（含全屏应用与游戏）。

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP,
    WM_QUIT,
};

use crate::keycodes::{MOUSE_L, MOUSE_M, MOUSE_R, MOUSE_X1, MOUSE_X2};
use crate::winapi::KP_INJECT_TAG;

pub const SLOT_TARGET: u8 = 0;
pub const SLOT_HOTKEY: u8 = 1;
pub const SLOT_STOP: u8 = 2;

pub const MSG_TOGGLE: u32 = WM_APP + 1;
pub const MSG_EMERGENCY: u32 = WM_APP + 2;
pub const MSG_CAPTURED: u32 = WM_APP + 3;
/// 本程序前台时按下滑鼠后退侧键（XButton1）：交给主窗口返回上一页。
pub const MSG_BACK: u32 = WM_APP + 4;

const LLKHF_INJECTED: u32 = 0x10;
const LLMHF_INJECTED: u32 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookSignal {
    Toggle,
    Emergency,
    Captured(u8, u32),
    Back,
}

#[derive(Debug)]
pub struct HookRuntime {
    hotkey: u32,
    stop_key: u32,
    capture_slot: Option<u8>,
    pressed: HashSet<u32>,
    swallowed: HashSet<u32>,
    allow_injected: bool,
    whitelist_enabled: bool,
    /// 预归一化的白名单路径键：热键触发时只归一化前台路径一次，避免每次重算整张名单。
    whitelist_keys: Vec<String>,
}

impl HookRuntime {
    pub fn new(hotkey: u32, stop_key: u32, allow_injected: bool) -> Self {
        Self {
            hotkey,
            stop_key,
            capture_slot: None,
            pressed: HashSet::new(),
            swallowed: HashSet::new(),
            allow_injected,
            whitelist_enabled: false,
            whitelist_keys: Vec::new(),
        }
    }

    pub fn set_hotkeys(&mut self, hotkey: u32, stop_key: u32) {
        self.hotkey = hotkey;
        self.stop_key = stop_key;
    }

    /// 更新白名单模式状态：开启后只有白名单程序前台才允许劫持全局快捷键，其它程序按键原样放行。
    pub fn set_whitelist(&mut self, enabled: bool, whitelist: &[String]) {
        self.whitelist_enabled = enabled;
        self.whitelist_keys.clear();
        if enabled {
            for path in whitelist {
                let key = crate::config::normalize_path_key(path);
                if !key.is_empty() && !self.whitelist_keys.contains(&key) {
                    self.whitelist_keys.push(key);
                }
            }
        }
    }

    fn path_whitelisted(&self, path: &str) -> bool {
        let key = crate::config::normalize_path_key(path);
        !key.is_empty() && self.whitelist_keys.iter().any(|p| p == &key)
    }

    pub fn begin_capture(&mut self, slot: u8) {
        self.capture_slot = Some(slot);
    }

    pub fn cancel_capture(&mut self) {
        self.capture_slot = None;
    }

    /// 处理一次按键事件，返回 (是否吞掉事件, 需要通知主窗口的信号)。
    pub fn on_key(&mut self, key: u32, down: bool, injected: bool) -> (bool, Option<HookSignal>) {
        self.on_key_ex(key, down, injected, false, true)
    }

    /// 同 [`on_key`]，额外支持：
    /// - `immune`：KeyPulse 自身前台时免疫所有全局快捷键（捕获模式仍优先；鼠标后退侧键与右键转为返回上一页）；
    /// - `foreground_whitelisted`：白名单模式开启时，仅白名单前台程序才吞掉快捷键，否则原样放行。
    pub fn on_key_ex(
        &mut self,
        key: u32,
        down: bool,
        injected: bool,
        immune: bool,
        foreground_whitelisted: bool,
    ) -> (bool, Option<HookSignal>) {
        if injected && !self.allow_injected {
            return (false, None);
        }
        if down {
            if !self.pressed.insert(key) {
                // 自动重复：如果首次按下被吞掉，重复事件也一并吞掉
                return (self.swallowed.contains(&key), None);
            }
            if let Some(slot) = self.capture_slot.take() {
                self.swallowed.insert(key);
                return (true, Some(HookSignal::Captured(slot, key)));
            }
            if immune {
                if key == MOUSE_X1 || key == MOUSE_R {
                    self.swallowed.insert(key);
                    return (true, Some(HookSignal::Back));
                }
                // 自身前台：不吞事件、不触发全局启停/急停
                return (false, None);
            }
            if key != 0 && (key == self.hotkey || key == self.stop_key) {
                if self.whitelist_enabled && !foreground_whitelisted {
                    // 白名单模式：非白名单前台程序不劫持按键，保留其原有系统/程序逻辑
                    return (false, None);
                }
                self.swallowed.insert(key);
                let signal = if key == self.hotkey { HookSignal::Toggle } else { HookSignal::Emergency };
                return (true, Some(signal));
            }
            (false, None)
        } else {
            self.pressed.remove(&key);
            if self.swallowed.remove(&key) {
                (true, None)
            } else {
                (false, None)
            }
        }
    }
}

struct Shared {
    runtime: Mutex<HookRuntime>,
    hwnd: Mutex<usize>,
}

static ONCE: Mutex<Option<Arc<Shared>>> = Mutex::new(None);
static HOOK_TID: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static KBD_HOOK: RefCell<isize> = const { RefCell::new(0) };
    static MS_HOOK: RefCell<isize> = const { RefCell::new(0) };
}

fn post_signal(signal: HookSignal) {
    let (hwnd, msg, wp, lp) = {
        let guard = match ONCE.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(shared) = guard.as_ref() else { return };
        let hwnd = *shared.hwnd.lock().unwrap_or_else(|e| e.into_inner());
        match signal {
            HookSignal::Toggle => (hwnd, MSG_TOGGLE, 0u32, 0isize),
            HookSignal::Emergency => (hwnd, MSG_EMERGENCY, 0u32, 0isize),
            HookSignal::Captured(slot, key) => (hwnd, MSG_CAPTURED, slot as u32, key as isize),
            HookSignal::Back => (hwnd, MSG_BACK, 0u32, 0isize),
        }
    };
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, msg, wp as WPARAM, lp as LPARAM);
        }
    }
}

fn dispatch(key: u32, down: bool, injected: bool) -> bool {
    let outcome = {
        let guard = match ONCE.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        let Some(shared) = guard.as_ref() else { return false };
        let mut rt = shared.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let relevant = !injected || rt.allow_injected;
        let special = key != 0 && (key == rt.hotkey || key == rt.stop_key);
        let first_down = down && !rt.pressed.contains(&key);
        let capture_active = rt.capture_slot.is_some();
        let back_key = key == MOUSE_X1 || key == MOUSE_R;
        // 只有首次按下的捕获键 / 鼠标后退键 / 全局热键才需要查询前台，普通按键和抬起事件零系统调用。
        let need_immune = first_down
            && relevant
            && !capture_active
            && (back_key || special);
        let self_fg = need_immune && crate::winapi::foreground_is_self_process();
        // 鼠标后退/右键仅当光标在本程序窗口范围内时才劫持为返回；光标在外部时直接放行，
        // 保持 Windows 默认操作逻辑（即使该侧键同时被配置为热键，自身前台时也不触发热键）。
        if first_down && relevant && back_key && (capture_active || self_fg) {
            if !crate::winapi::cursor_over_self_window() {
                return false;
            }
        }
        let immune = self_fg;
        // 仅当白名单模式开启且按下的正是全局热键/急停键时，才查询前台程序路径。
        let need_fg_check =
            rt.whitelist_enabled && !immune && special && first_down && relevant && !capture_active;
        let foreground_whitelisted = if need_fg_check {
            match crate::winapi::foreground_exe_path() {
                Some(path) => rt.path_whitelisted(&path),
                None => false,
            }
        } else {
            true
        };
        rt.on_key_ex(key, down, injected, immune, foreground_whitelisted)
    };
    let (swallow, sig) = outcome;
    if let Some(s) = sig {
        post_signal(s);
    }
    swallow
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == 0 {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        // 忽略自己注入的事件，避免自触发
        if kb.flags & LLKHF_INJECTED == 0 || kb.dwExtraInfo != KP_INJECT_TAG {
            let down = wparam == 0x0100; // WM_KEYDOWN
            let up = wparam == 0x0101; // WM_KEYUP
            if down || up {
                if dispatch(kb.vkCode, down, kb.flags & LLKHF_INJECTED != 0) {
                    return 1;
                }
            }
        }
    }
    let hook = KBD_HOOK.with(|h| *h.borrow()) as windows_sys::Win32::UI::WindowsAndMessaging::HHOOK;
    CallNextHookEx(hook, code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == 0 {
        let ms = &*(lparam as *const MSLLHOOKSTRUCT);
        let injected = ms.flags & LLMHF_INJECTED != 0;
        // 与键盘钩子一致：只忽略连点引擎自己注入（带 KP_INJECT_TAG）的事件；
        // 真实鼠标事件以及其它程序注入的鼠标事件都要正常处理（否则鼠标键捕获/热键失效）。
        if !injected || ms.dwExtraInfo != KP_INJECT_TAG {
            let key = match wparam {
                0x0201 | 0x0202 => Some(MOUSE_L), // LBUTTONDOWN/UP
                0x0204 | 0x0205 => Some(MOUSE_R), // RBUTTONDOWN/UP
                0x0207 | 0x0208 => Some(MOUSE_M), // MBUTTONDOWN/UP
                0x020B | 0x020C => {
                    let btn = (ms.mouseData >> 16) & 0xFFFF;
                    match btn {
                        1 => Some(MOUSE_X1),
                        2 => Some(MOUSE_X2),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(k) = key {
                let down = matches!(wparam, 0x0201 | 0x0204 | 0x0207 | 0x020B);
                if dispatch(k, down, injected) {
                    return 1;
                }
            }
        }
    }
    let hook = MS_HOOK.with(|h| *h.borrow()) as windows_sys::Win32::UI::WindowsAndMessaging::HHOOK;
    CallNextHookEx(hook, code, wparam, lparam)
}

unsafe fn hook_thread(tx: SyncSender<Result<(), String>>) {
    let tid = GetCurrentThreadId();
    let mut msg: MSG = std::mem::zeroed();
    PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);

    let hinst: HINSTANCE = GetModuleHandleW(std::ptr::null());
    let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hinst, 0);
    if kb.is_null() {
        let _ = tx.send(Err(format!("键盘钩子安装失败（WinError {}）", GetLastError())));
        return;
    }
    let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0);
    if ms.is_null() {
        // 任一类钩子失败都整体视为失败：卸载已装的键盘钩子，避免静默半残
        let err = format!("鼠标钩子安装失败（WinError {}）", GetLastError());
        UnhookWindowsHookEx(kb);
        let _ = tx.send(Err(err));
        return;
    }
    KBD_HOOK.with(|h| *h.borrow_mut() = kb as isize);
    MS_HOOK.with(|h| *h.borrow_mut() = ms as isize);
    HOOK_TID.store(tid, Ordering::SeqCst);
    let _ = tx.send(Ok(()));

    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
    UnhookWindowsHookEx(ms);
    UnhookWindowsHookEx(kb);
    HOOK_TID.store(0, Ordering::SeqCst);
}

pub struct InputHook {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
    tid: u32,
}

impl InputHook {
    /// 启动钩子线程。失败返回中文错误说明。
    pub fn start(hwnd: HWND, hotkey: u32, stop_key: u32, allow_injected: bool) -> Result<InputHook, String> {
        let shared = Arc::new(Shared {
            runtime: Mutex::new(HookRuntime::new(hotkey, stop_key, allow_injected)),
            hwnd: Mutex::new(hwnd as usize),
        });
        {
            let mut guard = ONCE.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_some() {
                return Err("全局钩子已启动".to_string());
            }
            *guard = Some(shared.clone());
        }
        let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let handle = thread::Builder::new()
            .name("KeyPulseHook".to_string())
            .stack_size(128 * 1024)
            .spawn(move || unsafe { hook_thread(tx) });
        let handle = match handle {
            Ok(h) => h,
            Err(_) => {
                let mut guard = ONCE.lock().unwrap_or_else(|e| e.into_inner());
                *guard = None;
                return Err("全局钩子线程创建失败".to_string());
            }
        };
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => {
                let tid = HOOK_TID.load(Ordering::SeqCst);
                Ok(InputHook { shared, handle: Some(handle), tid })
            }
            Ok(Err(e)) => {
                let _ = handle.join();
                let mut guard = ONCE.lock().unwrap_or_else(|e| e.into_inner());
                *guard = None;
                Err(e)
            }
            Err(_) => {
                // 超时：发 WM_QUIT 让线程自行退出
                let tid = HOOK_TID.load(Ordering::SeqCst);
                if tid != 0 {
                    unsafe {
                        PostThreadMessageW(tid, WM_QUIT, 0, 0);
                    }
                }
                let _ = handle.join();
                let mut guard = ONCE.lock().unwrap_or_else(|e| e.into_inner());
                *guard = None;
                Err("全局钩子启动超时".to_string())
            }
        }
    }

    pub fn set_hotkeys(&self, hotkey: u32, stop_key: u32) {
        self.shared.runtime.lock().unwrap_or_else(|e| e.into_inner()).set_hotkeys(hotkey, stop_key);
    }

    pub fn set_whitelist(&self, enabled: bool, whitelist: &[String]) {
        self.shared.runtime.lock().unwrap_or_else(|e| e.into_inner()).set_whitelist(enabled, whitelist);
    }

    pub fn begin_capture(&self, slot: u8) {
        self.shared.runtime.lock().unwrap_or_else(|e| e.into_inner()).begin_capture(slot);
    }

    pub fn cancel_capture(&self) {
        self.shared.runtime.lock().unwrap_or_else(|e| e.into_inner()).cancel_capture();
    }

    pub fn shutdown(&mut self) {
        if let Some(h) = self.handle.take() {
            let tid = self.tid;
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            let _ = h.join();
        }
        let mut guard = ONCE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

impl Drop for InputHook {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_capture_and_hotkeys() {
        let mut rt = HookRuntime::new(0x77, 0x78, false);
        // 普通按键放行
        assert_eq!(rt.on_key(0x20, true, false), (false, None));
        assert_eq!(rt.on_key(0x20, false, false), (false, None));

        // 启停热键：按下吞掉并通知，自动重复也吞掉且不重复触发，抬起吞掉
        assert_eq!(rt.on_key(0x77, true, false), (true, Some(HookSignal::Toggle)));
        assert_eq!(rt.on_key(0x77, true, false), (true, None));
        assert_eq!(rt.on_key(0x77, false, false), (true, None));
        assert_eq!(rt.on_key(0x77, false, false), (false, None));

        // 急停
        assert_eq!(rt.on_key(0x78, true, false), (true, Some(HookSignal::Emergency)));
        assert_eq!(rt.on_key(0x78, false, false), (true, None));

        // 注入事件被忽略，不进入 pressed
        assert_eq!(rt.on_key(0x77, true, true), (false, None));
        assert_eq!(rt.on_key(0x77, false, true), (false, None));

        // 捕获优先于热键
        rt.begin_capture(SLOT_HOTKEY);
        assert_eq!(rt.on_key(0x77, true, false), (true, Some(HookSignal::Captured(SLOT_HOTKEY, 0x77))));
        assert!(rt.capture_slot.is_none());
        assert_eq!(rt.on_key(0x77, false, false), (true, None));
    }

    #[test]
    fn capture_accepts_mouse_buttons_including_left_right() {
        let mut rt = HookRuntime::new(0x77, 0x78, false);
        for (slot, key) in [(SLOT_TARGET, MOUSE_L), (SLOT_HOTKEY, MOUSE_R), (SLOT_STOP, MOUSE_X1)] {
            rt.begin_capture(slot);
            assert_eq!(rt.on_key(key, true, false), (true, Some(HookSignal::Captured(slot, key))));
            assert_eq!(rt.on_key(key, false, false), (true, None));
        }
        rt.begin_capture(SLOT_STOP);
        rt.cancel_capture();
        assert_eq!(rt.on_key(MOUSE_M, true, false), (false, None));
    }

    #[test]
    fn allow_injected_for_tests() {
        let mut rt = HookRuntime::new(0x77, 0x78, true);
        assert_eq!(rt.on_key(0x77, true, true), (true, Some(HookSignal::Toggle)));
        assert_eq!(rt.on_key(0x77, false, true), (true, None));
    }

    #[test]
    fn self_foreground_immunity_and_mouse_back() {
        let mut rt = HookRuntime::new(MOUSE_X1, 0x78, false);
        // 鼠标后退侧键与右键：自身前台时转为返回上一页并吞掉事件
        for key in [MOUSE_X1, MOUSE_R] {
            assert_eq!(rt.on_key_ex(key, true, false, true, true), (true, Some(HookSignal::Back)));
            assert_eq!(rt.on_key_ex(key, true, false, true, true), (true, None));
            assert_eq!(rt.on_key_ex(key, false, false, true, true), (true, None));
            assert_eq!(rt.on_key_ex(key, false, false, true, true), (false, None));
        }
        // 其它全局热键/急停在自身前台时不触发也不吞（即使白名单判定为非白名单）
        assert_eq!(rt.on_key_ex(0x78, true, false, true, false), (false, None));
        assert_eq!(rt.on_key_ex(0x78, false, false, true, false), (false, None));
        assert_eq!(rt.on_key_ex(0x77, true, false, true, false), (false, None));
        assert_eq!(rt.on_key_ex(0x77, false, false, true, false), (false, None));
        // 捕获模式仍优先于自身免疫（鼠标后退侧键 / 右键都被捕获而不是返回）
        rt.begin_capture(SLOT_HOTKEY);
        assert_eq!(rt.on_key_ex(MOUSE_X1, true, false, true, true), (true, Some(HookSignal::Captured(SLOT_HOTKEY, MOUSE_X1))));
        assert_eq!(rt.on_key_ex(MOUSE_X1, false, false, true, true), (true, None));
        rt.begin_capture(SLOT_TARGET);
        assert_eq!(rt.on_key_ex(MOUSE_R, true, false, true, true), (true, Some(HookSignal::Captured(SLOT_TARGET, MOUSE_R))));
        assert_eq!(rt.on_key_ex(MOUSE_R, false, false, true, true), (true, None));
        // 后台程序前台时恢复全局热键（切换回普通热键验证）
        rt.set_hotkeys(0x77, 0x78);
        assert_eq!(rt.on_key_ex(0x77, true, false, false, true), (true, Some(HookSignal::Toggle)));
        assert_eq!(rt.on_key_ex(0x77, false, false, false, true), (true, None));
    }

    #[test]
    fn whitelist_mode_only_hijacks_whitelisted_foreground() {
        let mut rt = HookRuntime::new(0x77, 0x78, false);
        rt.set_whitelist(true, &["C:\\Windows\\System32\\notepad.exe".to_string()]);
        assert!(rt.path_whitelisted(r"c:/windows/system32/NOTEPAD.EXE"));
        assert!(rt.path_whitelisted(r"\\?\C:\Windows\System32\notepad.exe"));
        assert!(!rt.path_whitelisted(r"C:\Windows\System32\other.exe"));
        // 非白名单程序前台：热键与急停都放行、不触发、不吞掉
        assert_eq!(rt.on_key_ex(0x77, true, false, false, false), (false, None));
        assert_eq!(rt.on_key_ex(0x77, true, false, false, false), (false, None)); // 自动重复也放行
        assert_eq!(rt.on_key_ex(0x77, false, false, false, false), (false, None));
        assert_eq!(rt.on_key_ex(0x78, true, false, false, false), (false, None));
        assert_eq!(rt.on_key_ex(0x78, false, false, false, false), (false, None));
        // 白名单程序前台：正常劫持并触发
        assert_eq!(rt.on_key_ex(0x77, true, false, false, true), (true, Some(HookSignal::Toggle)));
        assert_eq!(rt.on_key_ex(0x77, false, false, false, true), (true, None));
        assert_eq!(rt.on_key_ex(0x78, true, false, false, true), (true, Some(HookSignal::Emergency)));
        assert_eq!(rt.on_key_ex(0x78, false, false, false, true), (true, None));
        // 关闭白名单模式：无论前台是否在名单内都照旧劫持
        rt.set_whitelist(false, &[]);
        assert_eq!(rt.on_key_ex(0x77, true, false, false, false), (true, Some(HookSignal::Toggle)));
        assert_eq!(rt.on_key_ex(0x77, false, false, false, false), (true, None));
        // 鼠标后退侧键 / 右键在白名单开启 + 非白名单前台时也放行（系统/程序原有逻辑）
        rt.set_whitelist(true, &[]);
        for key in [MOUSE_X1, MOUSE_R] {
            assert_eq!(rt.on_key_ex(key, true, false, false, false), (false, None));
            assert_eq!(rt.on_key_ex(key, false, false, false, false), (false, None));
        }
        rt.set_hotkeys(MOUSE_X1, 0x78);
        assert_eq!(rt.on_key_ex(MOUSE_X1, true, false, false, false), (false, None));
        assert_eq!(rt.on_key_ex(MOUSE_X1, false, false, false, false), (false, None));
    }
}