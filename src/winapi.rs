//! Win32 底层封装：输入注入、键码映射、权限检测、DWM、路径与原子替换、前台程序查询、文件选择。

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::Graphics::GdiPlus::GpBitmap;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
    SetProcessWorkingSetSize, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYBD_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows_sys::Win32::UI::Shell::{
    IsUserAnAdmin, SHDefExtractIconW, SHGetFileInfoW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetCursorInfo, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, SetWindowPos, SystemParametersInfoW,
    WindowFromPoint, CURSORINFO, CURSOR_SHOWING, GWL_EXSTYLE, GW_OWNER, HICON, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_TOOLWINDOW,
};

use crate::keycodes::{MOUSE_L, MOUSE_M, MOUSE_R, MOUSE_X1, MOUSE_X2};

/// 注入事件标记：低级钩子据此识别自己发出的按键，避免自触发。
pub const KP_INJECT_TAG: usize = 0x4B50;

const MAPVK_VK_TO_VSC_EX: u32 = 4;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
const DWMWCP_ROUND: u32 = 2;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// 扫描码模式下哪些 VK 属于扩展键（E0 前缀）。
fn is_extended_vk(vk: u32) -> bool {
    matches!(
        vk,
        0x21..=0x28
            | 0x2C
            | 0x2D
            | 0x2E
            | 0x5B
            | 0x5C
            | 0x5D
            | 0x6F
            | 0x90
            | 0xA3
            | 0xA5
    )
}

/// 把 VK 解析为 (扫描码, 是否扩展键)；Pause 等特殊键退回 VK 注入。
pub fn vk_to_scan(vk: u32) -> Option<(u16, bool)> {
    if vk == 0x13 {
        return None;
    }
    let r = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) };
    let scan = (r & 0xFF) as u16;
    if scan == 0 {
        return None;
    }
    let ext = ((r >> 8) == 0xE0) || is_extended_vk(vk);
    Some((scan, ext))
}

pub fn supports_scancode(key_id: u32) -> bool {
    key_id < 0x2000 && vk_to_scan(key_id).is_some()
}

/// 向系统注入一次按键按下 / 抬起。返回 SendInput 是否被接受。
pub fn inject_key(key_id: u32, down: bool, use_scancode: bool) -> bool {
    let input = if key_id >= 0x2000 {
        let (dn, up, data): (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, u32) = match key_id {
            MOUSE_L => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            MOUSE_R => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            MOUSE_M => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            MOUSE_X1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
            MOUSE_X2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
            _ => return false,
        };
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data, dwFlags: if down { dn } else { up }, time: 0, dwExtraInfo: KP_INJECT_TAG } },
        }
    } else {
        let mut flags: KEYBD_EVENT_FLAGS = if down { 0 } else { KEYEVENTF_KEYUP };
        let mut vk: u16 = 0;
        let mut scan: u16 = 0;
        let mut used_scan = false;
        if use_scancode {
            if let Some((sc, ext)) = vk_to_scan(key_id) {
                flags |= KEYEVENTF_SCANCODE;
                if ext {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                scan = sc;
                used_scan = true;
            }
        }
        if !used_scan {
            vk = key_id as u16;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk as VIRTUAL_KEY, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: KP_INJECT_TAG } },
        }
    };
    unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) == 1 }
}

/// 去掉 DWM 的 1px 边框线，同时保留原生满强度阴影与 8px 圆角。
pub fn dwm_strip_border(hwnd: HWND) {
    let color: u32 = DWMWA_COLOR_NONE;
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &color as *const u32 as *const c_void, 4);
        let pref: u32 = DWMWCP_ROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const u32 as *const c_void, 4);
    }
}

pub fn dpi_scale() -> f32 {
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

/// 窗口所在显示器的 DPI 缩放（Per-Monitor V2 下随窗口移动变化）。
pub fn dpi_scale_for_window(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        dpi_scale()
    } else {
        dpi as f32 / 96.0
    }
}

/// 屏幕坐标点所在显示器的 DPI 缩放；取该点窗口的 DPI，失败时回退系统 DPI。
pub fn dpi_scale_at_point(x: i32, y: i32) -> f32 {
    let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if !hwnd.is_null() {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi != 0 {
            return dpi as f32 / 96.0;
        }
    }
    dpi_scale()
}

pub fn set_working_set_small() {
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// 系统是否允许界面动画（“设置 > 辅助功能 > 视觉效果 > 动画效果”）。
pub fn animations_enabled() -> bool {
    let mut enabled: i32 = 1;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut enabled as *mut i32 as *mut c_void,
            0,
        )
    };
    ok == 0 || enabled != 0
}

fn primary_work_area() -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut c_void, 0)
    };
    if ok == 0 || r.right <= r.left || r.bottom <= r.top {
        unsafe {
            r = RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            };
        }
    }
    r
}

/// 屏幕坐标点所在显示器的工作区（多显示器下不再固定返回主屏）。
pub fn work_area_at(x: i32, y: i32) -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if !mon.is_null() {
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut info) != 0 {
                return info.rcWork;
            }
        }
    }
    primary_work_area()
}

pub fn move_window(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        SetWindowPos(hwnd, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

pub fn window_rect(hwnd: HWND) -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        GetWindowRect(hwnd, &mut r);
    }
    r
}

pub fn exe_path() -> PathBuf {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    let mut buf = vec![0u16; 1024];
    loop {
        let n = unsafe { GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 {
            return PathBuf::new();
        }
        if n < buf.len() {
            buf.truncate(n);
            return PathBuf::from(std::ffi::OsString::from_wide(&buf));
        }
        buf.resize(buf.len() * 2, 0);
    }
}

pub fn exe_dir() -> PathBuf {
    exe_path().parent().map(|p| p.to_path_buf()).unwrap_or_default()
}

/// 原子替换文件（MoveFileExW + REPLACE_EXISTING）。
pub fn replace_file(src: &std::path::Path, dst: &std::path::Path) -> Result<(), ()> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};
    let s = wide(&src.to_string_lossy());
    let d = wide(&dst.to_string_lossy());
    let ok = unsafe { MoveFileExW(s.as_ptr(), d.as_ptr(), MOVEFILE_REPLACE_EXISTING) };
    if ok != 0 {
        Ok(())
    } else {
        Err(())
    }
}

/// 程序的显示资源：应用名 + 高清图标。白名单列表与运行中程序列表共用（尽量复用缓存）。
pub struct AppVisual {
    pub name: String,
    /// 仅当 GDI+ 位图创建失败时保留，作为 DrawIconEx 兜底。
    pub icon: HICON,
    /// 由 HICON 转换的高清位图，正常情况非空；绘制时用 GDI+ 高分缩放到行内尺寸。
    pub bitmap: *mut GpBitmap,
}

impl AppVisual {
    pub fn from_path(path: &str) -> Self {
        let name = app_display_name(path);
        let mut icon = file_icon(path);
        let bitmap = if icon.is_null() {
            std::ptr::null_mut()
        } else {
            crate::gfx::icon_bitmap_from_hicon(icon)
        };
        // 已成功转成位图后 HICON 不再需要，立即释放，避免每个进程双份占用
        if !bitmap.is_null() && !icon.is_null() {
            unsafe {
                DestroyIcon(icon);
            }
            icon = std::ptr::null_mut();
        }
        Self { name, icon, bitmap }
    }
}

impl Drop for AppVisual {
    fn drop(&mut self) {
        if !self.bitmap.is_null() {
            crate::gfx::dispose_icon_bitmap(self.bitmap);
            self.bitmap = std::ptr::null_mut();
        }
        if !self.icon.is_null() {
            unsafe {
                DestroyIcon(self.icon);
            }
            self.icon = std::ptr::null_mut();
        }
    }
}

/// 当前进程之外的运行中程序（按完整 exe 路径去重；有可见主窗口的排前面）。
pub struct RunningProcess {
    pub path: String,
    /// 预归一化的路径键（小写、统一分隔符），用于白名单命中判断，避免每次重绘重复分配
    pub key: String,
    pub has_window: bool,
    pub visual: AppVisual,
}

fn process_image_path_buf(pid: u32, buf: &mut [u16; 1024]) -> Option<usize> {
    if pid == 0 {
        return None;
    }
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) };
    unsafe {
        CloseHandle(h);
    }
    if ok == 0 || len == 0 {
        None
    } else {
        Some(len as usize)
    }
}

fn process_image_path(pid: u32) -> Option<String> {
    let mut buf = [0u16; 1024];
    let len = process_image_path_buf(pid, &mut buf)?;
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn wide_eq_ascii_ci(wide: &[u16], text: &str) -> bool {
    wide.len() == text.len()
        && wide
            .iter()
            .zip(text.bytes())
            .all(|(&c, b)| c < 128 && ((c as u8) | 0x20) == (b | 0x20))
}

/// ApplicationFrameHost 只是 UWP 应用的外框宿主，任务管理器不会把它算作前台应用。
fn is_application_frame_host(pid: u32) -> bool {
    let mut buf = [0u16; 1024];
    let Some(len) = process_image_path_buf(pid, &mut buf) else {
        return false;
    };
    let slice = &buf[..len];
    let start = slice
        .iter()
        .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)
        .map_or(0, |i| i + 1);
    let name = &slice[start..];
    let stem = if name.len() >= 4 && wide_eq_ascii_ci(&name[name.len() - 4..], ".exe") {
        &name[..name.len() - 4]
    } else {
        name
    };
    wide_eq_ascii_ci(stem, "applicationframehost")
}

pub fn short_file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or(path)
}

fn stem_without_exe(path: &str) -> String {
    let fname = short_file_name(path);
    if fname.len() > 4 && fname[fname.len() - 4..].eq_ignore_ascii_case(".exe") {
        fname[..fname.len() - 4].to_string()
    } else {
        fname.to_string()
    }
}

unsafe fn version_string(block: *const c_void, block_len: usize, sub: &str) -> Option<String> {
    let sub_w = wide(sub);
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len: u32 = 0;
    if VerQueryValueW(block, sub_w.as_ptr(), &mut ptr, &mut len) == 0 || ptr.is_null() {
        return None;
    }
    let base = block as usize;
    let p = ptr as usize;
    if p < base || p >= base + block_len {
        return None;
    }
    let max_words = (block_len - (p - base)) / 2;
    let words = std::slice::from_raw_parts(ptr as *const u16, max_words);
    let end = words.iter().position(|&c| c == 0).unwrap_or(words.len());
    let text = String::from_utf16_lossy(&words[..end]).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 读取 exe 的版本资源，优先 FileDescription（应用显示名），其次 ProductName。
fn version_display_name(path: &str) -> Option<String> {
    let w = wide(path);
    let mut handle: u32 = 0;
    let size = unsafe { GetFileVersionInfoSizeW(w.as_ptr(), &mut handle) } as usize;
    if size == 0 {
        return None;
    }
    let mut block: Vec<u8> = vec![0; size];
    if unsafe { GetFileVersionInfoW(w.as_ptr(), 0, size as u32, block.as_mut_ptr() as *mut c_void) } == 0 {
        return None;
    }
    let base = block.as_ptr() as *const c_void;
    let mut translations: Vec<(u16, u16)> = Vec::new();
    let trans_key = wide("\\VarFileInfo\\Translation");
    let mut tptr: *mut c_void = std::ptr::null_mut();
    let mut tlen: u32 = 0;
    unsafe {
        if VerQueryValueW(base, trans_key.as_ptr(), &mut tptr, &mut tlen) != 0
            && !tptr.is_null()
            && tlen >= 4
        {
            let count = (tlen as usize / 4).min(16);
            let pairs = std::slice::from_raw_parts(tptr as *const [u16; 2], count);
            for &[lang, cp] in pairs {
                translations.push((lang, cp));
            }
        }
    }
    if translations.is_empty() {
        translations.push((0x0409, 0x04B0));
        translations.push((0x0804, 0x04B0));
    }
    for key in ["FileDescription", "ProductName"] {
        for &(lang, cp) in &translations {
            let sub = format!("\\StringFileInfo\\{:04X}{:04X}\\{}", lang, cp, key);
            if let Some(text) = unsafe { version_string(base, size, &sub) } {
                // 纯数字/空白或只有扩展名的描述不算有效应用名
                if !text.eq_ignore_ascii_case("exe") && !text.eq_ignore_ascii_case(key) {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn app_display_name(path: &str) -> String {
    version_display_name(path).unwrap_or_else(|| stem_without_exe(path))
}

fn file_icon(path: &str) -> HICON {
    const ICON_SIZE: u32 = 64;
    let w = wide(path);
    // 优先直接按 64×64 提取 exe 图标资源，避免 32×32 放大后发糊/马赛克
    let mut large: HICON = std::ptr::null_mut();
    let mut small: HICON = std::ptr::null_mut();
    let hr = unsafe {
        SHDefExtractIconW(
            w.as_ptr(),
            0,
            0,
            &mut large,
            &mut small,
            ICON_SIZE | (ICON_SIZE << 16),
        )
    };
    if !small.is_null() && small != large {
        unsafe {
            DestroyIcon(small);
        }
    }
    if hr >= 0 && !large.is_null() {
        return large;
    }
    if !large.is_null() {
        unsafe {
            DestroyIcon(large);
        }
    }
    // 个别 exe（如 ApplicationFrameHost）没有可取图标，退回 Shell 图标
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SHGetFileInfoW(
            w.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok != 0 && !info.hIcon.is_null() {
        info.hIcon
    } else {
        std::ptr::null_mut()
    }
}

/// 当前前台窗口所属进程 ID；没有前台窗口时返回 0。
pub fn foreground_pid() -> u32 {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return 0;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

/// 当前前台窗口是否属于 KeyPulse 自身进程。
pub fn foreground_is_self_process() -> bool {
    let pid = foreground_pid();
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// 系统鼠标光标当前是否处于显示状态（游戏隐藏光标后返回 false）。
pub fn cursor_is_visible() -> bool {
    let mut info: CURSORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
    let ok = unsafe { GetCursorInfo(&mut info) } != 0;
    ok && (info.flags & CURSOR_SHOWING) != 0 && !info.hCursor.is_null()
}

/// 鼠标光标当前是否位于 KeyPulse 自身窗口范围内（不含被其它窗口覆盖的区域）。
pub fn cursor_over_self_window() -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return false;
    }
    let hwnd = unsafe { WindowFromPoint(pt) };
    if hwnd.is_null() {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// 当前前台窗口所属进程的完整可执行文件路径；无法获取时返回 None。
pub fn foreground_exe_path() -> Option<String> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    process_image_path(pid)
}

/// 对齐任务管理器的「应用」判定：可见、无所有者、非工具窗口、未被 DWM 隐藏且尺寸有效。
fn is_app_window(hwnd: HWND) -> bool {
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return false;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW != 0 {
            return false;
        }
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            return false;
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        ) == 0
            && cloaked != 0
        {
            return false;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return false;
        }
        rc.right > rc.left && rc.bottom > rc.top
    }
}

unsafe extern "system" fn enum_visible_window(hwnd: HWND, lparam: LPARAM) -> i32 {
    if is_app_window(hwnd) {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 && !is_application_frame_host(pid) {
            let set = &mut *(lparam as *mut HashSet<u32>);
            set.insert(pid);
        }
    }
    1
}

/// 读取当前运行中的程序（含前台应用与后台进程）；读取失败的受保护进程会被跳过。
/// 传入上一轮结果时，按 exe 路径复用已缓存的高清图标与显示名，避免每秒刷新都重新提取图标。
pub fn enumerate_running_processes(previous: Vec<RunningProcess>) -> Vec<RunningProcess> {
    let mut visible_pids: HashSet<u32> = HashSet::new();
    unsafe {
        EnumWindows(Some(enum_visible_window), &mut visible_pids as *mut _ as LPARAM);
    }

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut cached: HashMap<String, RunningProcess> = previous
        .into_iter()
        .map(|p| (p.key.clone(), p))
        .collect();
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut items: Vec<RunningProcess> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut pe) };
    while ok != 0 {
        let pid = pe.th32ProcessID;
        if pid != 0 && pid != self_pid {
            if let Some(path) = process_image_path(pid) {
                let key = crate::config::normalize_path_key(&path);
                if !key.is_empty() {
                    let has_window = visible_pids.contains(&pid);
                    if let Some(&i) = index.get(&key) {
                        if has_window {
                            items[i].has_window = true;
                        }
                    } else if let Some(mut old) = cached.remove(&key) {
                        old.has_window = has_window;
                        index.insert(key, items.len());
                        items.push(old);
                    } else {
                        let visual = AppVisual::from_path(&path);
                        index.insert(key.clone(), items.len());
                        items.push(RunningProcess {
                            path,
                            key,
                            has_window,
                            visual,
                        });
                    }
                }
            }
        }
        ok = unsafe { Process32NextW(snap, &mut pe) };
    }
    unsafe {
        CloseHandle(snap);
    }
    // 大小写不敏感排序不分配临时小写字符串，避免每秒刷新排序时产生大量短命堆分配
    fn cmp_text_ci(a: &str, b: &str) -> std::cmp::Ordering {
        let mut ai = a.chars().flat_map(char::to_lowercase);
        let mut bi = b.chars().flat_map(char::to_lowercase);
        loop {
            match (ai.next(), bi.next()) {
                (Some(x), Some(y)) => match x.cmp(&y) {
                    std::cmp::Ordering::Equal => continue,
                    other => return other,
                },
                (Some(_), None) => return std::cmp::Ordering::Greater,
                (None, Some(_)) => return std::cmp::Ordering::Less,
                (None, None) => return std::cmp::Ordering::Equal,
            }
        }
    }
    items.sort_by(|a, b| {
        b.has_window
            .cmp(&a.has_window)
            .then_with(|| cmp_text_ci(&a.visual.name, &b.visual.name))
            .then_with(|| cmp_text_ci(&a.path, &b.path))
    });
    items
}

/// 弹出系统文件选择框，选择一个程序（.exe）并返回完整路径；取消返回 None。
pub fn pick_executable(owner: HWND) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let filter: Vec<u16> = "程序文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();
    let title = wide("选择要加入白名单的程序");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// 以管理员身份重新启动当前 exe。
pub fn relaunch_as_admin() -> bool {
    let exe = wide(&exe_path().to_string_lossy());
    let verb = wide("runas");
    // 显式标记为“提权重启”模式：新进程等待旧进程释放单实例互斥量，
    // 而不是把仍在退出的旧进程当成普通重复启动去激活。
    let params = wide("--replace");
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            exe.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    // ShellExecuteW 返回值 > 32 表示成功
    (r as usize) > 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_codes_resolve() {
        let (sc, ext) = vk_to_scan(0x20).unwrap();
        assert_eq!(sc, 0x39);
        assert!(!ext);
        let (sc, ext) = vk_to_scan(0x25).unwrap(); // 左方向键，扩展键
        assert_eq!(sc, 0x4B);
        assert!(ext);
        assert!(vk_to_scan(0x13).is_none()); // Pause 走 VK 回退
        assert!(!supports_scancode(0x2001));
    }

    #[test]
    fn wide_is_null_terminated_utf16() {
        let w = wide("空格");
        assert_eq!(*w.last().unwrap(), 0);
        assert_eq!(w.len(), 3);
    }
}