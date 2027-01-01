//! 自绘提示框（Tooltip）与托盘右键菜单：两个独立的小弹窗，不抢主窗口焦点。

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, EndPaint, InvalidateRect, SetWindowRgn, UpdateWindow, PAINTSTRUCT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, GetWindowLongPtrW, HTTRANSPARENT, HWND_TOPMOST,
    IDC_ARROW, LoadCursorW, MA_ACTIVATE, PostMessageW, RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, SWP_NOACTIVATE, WA_INACTIVE, WNDCLASSEXW, WM_ACTIVATE, WM_APP,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
const WM_MOUSELEAVE: u32 = 0x02A3;

use crate::gfx::{measure_text_logical, Align, Backbuffer, Canvas, WEIGHT_REGULAR};
use crate::theme::Palette;
use crate::winapi::{wide, work_area_at};

pub const WM_TRAY: u32 = WM_APP + 40;
pub const WM_MENU_ACTION: u32 = WM_APP + 20;

const SW_SHOWNOACTIVATE: i32 = 4;
const SW_SHOW: i32 = 5;

fn loword(v: usize) -> u32 {
    (v & 0xFFFF) as u32
}

/// 给 WS_POPUP 弹窗设置圆角窗口区域（GDI 区域归系统所有，替换时自动释放旧区域）。
fn set_round_region(hwnd: HWND, w_px: i32, h_px: i32, diameter: i32) {
    let d = diameter.max(2);
    let rgn = unsafe { CreateRoundRectRgn(0, 0, w_px + 1, h_px + 1, d, d) };
    if !rgn.is_null() {
        unsafe {
            SetWindowRgn(hwnd, rgn, 1);
        }
    }
}

/// 统一的弹窗显示流程：先定位并设置圆角区域，再一次性显示，避免先露出未裁剪的直角边框。
fn show_rounded_popup(hwnd: HWND, x: i32, y: i32, w_px: i32, h_px: i32, diameter: i32, activate: bool) {
    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w_px, h_px, SWP_NOACTIVATE);
        set_round_region(hwnd, w_px, h_px, diameter);
        if activate {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        } else {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        InvalidateRect(hwnd, null(), 0);
        UpdateWindow(hwnd);
    }
}

/// 把弹窗限制在工作区内（四周留 4px 边距，防止贴边的屏幕边缘截断圆角）。
fn clamp_popup_to_area(x: i32, y: i32, w_px: i32, h_px: i32, area: RECT) -> (i32, i32) {
    let mut x = x;
    let mut y = y;
    if x + w_px > area.right - 4 {
        x = area.right - w_px - 4;
    }
    if y + h_px > area.bottom - 4 {
        y = area.bottom - h_px - 4;
    }
    if x < area.left + 4 {
        x = area.left + 4;
    }
    if y < area.top + 4 {
        y = area.top + 4;
    }
    (x, y)
}

fn register_class(
    hinstance: HINSTANCE,
    class_name: &str,
    proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> bool {
    let class_w = wide(class_name);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: null_mut(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_w.as_ptr(),
        hIconSm: null_mut(),
    };
    unsafe { RegisterClassExW(&wc) != 0 }
}

// ====================== 提示框 ======================

struct TipData {
    text: String,
    bg: u32,
    fg: u32,
    border: u32,
    scale: f32,
}

static TIP: Mutex<Option<TipData>> = Mutex::new(None);
static TIP_VISIBLE: AtomicBool = AtomicBool::new(false);

pub fn create_tooltip(hinstance: HINSTANCE) -> HWND {
    register_class(hinstance, "KeyPulseTooltip", tooltip_proc);
    let class = wide("KeyPulseTooltip");
    let title = wide("KeyPulse Tooltip");
    unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        )
    }
}

fn tip_paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        BeginPaint(hwnd, &mut ps);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetClientRect(hwnd, &mut rc);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w > 0 && h > 0 {
            let data = TIP.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = data.as_ref() {
                if let Some(bb) = Backbuffer::new(w, h) {
                    let c = Canvas::new(&bb, d.scale);
                    let lw = w as f32 / d.scale;
                    let lh = h as f32 / d.scale;
                    c.fill_round(0.0, 0.0, lw, lh, 6.0, d.bg);
                    c.stroke_round(0.0, 0.0, lw, lh, 6.0, 1.0, d.border);
                    c.flush_shapes();
                    c.text(&d.text, 8.0, 4.0, lw - 16.0, lh - 8.0, 12.0, WEIGHT_REGULAR, d.fg, Align::Left, false);
                    c.flush_shapes();
                    bb.present(hwnd);
                }
            }
        }
        EndPaint(hwnd, &ps);
    }
}

pub fn show_tooltip(hwnd: HWND, text: &str, pal: &Palette, scale: f32) {
    if hwnd.is_null() || text.is_empty() {
        return;
    }
    let tw = measure_text_logical(scale, text, 12.0, WEIGHT_REGULAR);
    let w_px = ((tw + 16.0 + 2.0) * scale).round() as i32;
    let h_px = (25.0 * scale).round() as i32;
    {
        let mut data = TIP.lock().unwrap_or_else(|e| e.into_inner());
        *data = Some(TipData {
            text: text.to_string(),
            bg: pal.menu,
            fg: pal.text,
            border: pal.border_hi,
            scale,
        });
    }
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let area = work_area_at(pt.x, pt.y);
        let (x, y) = clamp_popup_to_area(
            pt.x + (10.0 * scale) as i32,
            pt.y + (20.0 * scale) as i32,
            w_px,
            h_px,
            area,
        );
        // WS_POPUP 弹窗没有 DWM 圆角裁剪，必须自建圆角窗口区域，否则圆角外会露出黑色直角底
        show_rounded_popup(hwnd, x, y, w_px, h_px, (12.0 * scale).round() as i32, false);
        TIP_VISIBLE.store(true, Ordering::SeqCst);
    }
}

pub fn hide_tooltip(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    if TIP_VISIBLE.swap(false, Ordering::SeqCst) {
        unsafe {
            ShowWindow(hwnd, 0);
        }
    }
    // 隐藏后释放最后一次提示文本，不让静态槽长期驻留堆内存
    let mut data = TIP.lock().unwrap_or_else(|e| e.into_inner());
    *data = None;
}

pub fn tooltip_visible() -> bool {
    TIP_VISIBLE.load(Ordering::SeqCst)
}

unsafe extern "system" fn tooltip_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_PAINT => {
            tip_paint(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ====================== 托盘右键菜单 ======================

#[derive(Clone)]
struct MenuData {
    main_hwnd: isize,
    bg: u32,
    fg: u32,
    border: u32,
    hover_bg: u32,
    running: bool,
    scale: f32,
    w_px: i32,
    hover: Option<usize>,
}

static MENU: Mutex<Option<MenuData>> = Mutex::new(None);
static MENU_VISIBLE: AtomicBool = AtomicBool::new(false);

const MENU_PAD: f32 = 6.0;
const MENU_ITEM_H: f32 = 31.0;
const MENU_SEP_BLOCK: f32 = 11.0;
const MENU_RADIUS: f32 = 10.0;

fn menu_item_texts(running: bool) -> [&'static str; 4] {
    ["显示主界面", if running { "暂停连点" } else { "开始连点" }, "", "退出"]
}

fn menu_geometry(scale: f32, running: bool) -> (f32, f32) {
    let texts = menu_item_texts(running);
    let mut max_text_w = 0.0f32;
    for (i, t) in texts.iter().enumerate() {
        if i == 2 {
            continue;
        }
        let w = measure_text_logical(scale, t, 12.5, WEIGHT_REGULAR);
        if w > max_text_w {
            max_text_w = w;
        }
    }
    let w = MENU_PAD * 2.0 + 12.0 + max_text_w + 24.0;
    let h = MENU_PAD * 2.0 + MENU_ITEM_H * 3.0 + MENU_SEP_BLOCK;
    (w.ceil(), h.ceil())
}

fn menu_item_rects(w_logical: f32, i: usize) -> (f32, f32, f32, f32) {
    let y = match i {
        0 => MENU_PAD,
        1 => MENU_PAD + MENU_ITEM_H,
        _ => MENU_PAD + MENU_ITEM_H * 2.0 + MENU_SEP_BLOCK,
    };
    (MENU_PAD, y, w_logical - MENU_PAD * 2.0, MENU_ITEM_H)
}

fn menu_item_at(d: &MenuData, x_px: i32, y_px: i32) -> Option<usize> {
    let x = x_px as f32 / d.scale;
    let y = y_px as f32 / d.scale;
    let w_logical = d.w_px as f32 / d.scale;
    // 菜单项编号：0 显示主界面、1 开始/暂停连点、2 分隔线（不可点）、3 退出
    for i in [0usize, 1, 3] {
        let (ix, iy, iw, ih) = menu_item_rects(w_logical, i);
        if x >= ix && x <= ix + iw && y >= iy && y <= iy + ih {
            return Some(i);
        }
    }
    None
}

pub fn create_menu(hinstance: HINSTANCE, main_hwnd: HWND) -> HWND {
    register_class(hinstance, "KeyPulseMenu", menu_proc);
    let class = wide("KeyPulseMenu");
    let title = wide("KeyPulse Menu");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            main_hwnd,
            null_mut(),
            hinstance,
            null_mut(),
        );
        if !hwnd.is_null() {
            SetWindowLongPtrW(hwnd, windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA, main_hwnd as isize);
        }
        hwnd
    }
}

pub fn show_menu(hwnd: HWND, pal: &Palette, scale: f32, running: bool, cursor_x: i32, cursor_y: i32) {
    if hwnd.is_null() {
        return;
    }
    let (w_logical, h_logical) = menu_geometry(scale, running);
    let w_px = (w_logical * scale).round() as i32;
    let h_px = (h_logical * scale).round() as i32;
    let main_hwnd = unsafe { GetWindowLongPtrW(hwnd, windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) };
    let data = MenuData {
        main_hwnd,
        bg: pal.menu,
        fg: pal.text,
        border: pal.border,
        hover_bg: pal.accent_soft,
        running,
        scale,
        w_px,
        hover: None,
    };
    {
        let mut slot = MENU.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(data);
    }
    let area = work_area_at(cursor_x, cursor_y);
        let mut x = cursor_x;
        let mut y = cursor_y;
        // 靠近右/下边缘时翻到光标左侧/上方
        if x + w_px > area.right - 4 {
            x = cursor_x - w_px;
        }
        if y + h_px > area.bottom - 4 {
            y = cursor_y - h_px;
        }
        let (x, y) = clamp_popup_to_area(x, y, w_px, h_px, area);
        // 与提示框同理：圆角外不能露出黑色直角底
        show_rounded_popup(hwnd, x, y, w_px, h_px, (MENU_RADIUS * 2.0 * scale).round() as i32, true);
        MENU_VISIBLE.store(true, Ordering::SeqCst);
}

pub fn hide_menu(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    if MENU_VISIBLE.swap(false, Ordering::SeqCst) {
        unsafe {
            ShowWindow(hwnd, 0);
        }
    }
    // 隐藏后释放菜单数据，避免静态槽长期保留
    let mut slot = MENU.lock().unwrap_or_else(|e| e.into_inner());
    *slot = None;
}

fn menu_paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        BeginPaint(hwnd, &mut ps);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetClientRect(hwnd, &mut rc);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w > 0 && h > 0 {
            let data = MENU.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(d) = data {
                if let Some(bb) = Backbuffer::new(w, h) {
                    let c = Canvas::new(&bb, d.scale);
                    let lw = w as f32 / d.scale;
                    let lh = h as f32 / d.scale;
                    c.fill_round(0.0, 0.0, lw, lh, MENU_RADIUS, d.bg);
                    c.stroke_round(0.0, 0.0, lw, lh, MENU_RADIUS, 1.0, d.border);
                    if let Some(i) = d.hover {
                        let (ix, iy, iw, ih) = menu_item_rects(lw, i);
                        c.fill_round(ix, iy, iw, ih, 6.0, d.hover_bg);
                    }
                    let sep_y = MENU_PAD + MENU_ITEM_H * 2.0 + 5.0;
                    c.draw_line(12.0, sep_y, lw - 12.0, sep_y, 1.0, d.border);
                    c.flush_shapes();
                    let texts = menu_item_texts(d.running);
                    for i in [0usize, 1, 3] {
                        let (ix, iy, iw, ih) = menu_item_rects(lw, i);
                        c.text(texts[i], ix + 12.0, iy, iw - 12.0 - 24.0, ih, 12.5, WEIGHT_REGULAR, d.fg, Align::Left, false);
                    }
                    bb.present(hwnd);
                }
            }
        }
        EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            menu_paint(hwnd);
            0
        }
        WM_MOUSEACTIVATE => MA_ACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut changed = false;
            {
                let mut slot = MENU.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(d) = slot.as_mut() {
                    let hit = menu_item_at(d, x, y);
                    if d.hover != hit {
                        d.hover = hit;
                        changed = true;
                    }
                }
            }
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            0
        }
        WM_MOUSELEAVE => {
            let mut changed = false;
            {
                let mut slot = MENU.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(d) = slot.as_mut() {
                    if d.hover.is_some() {
                        d.hover = None;
                        changed = true;
                    }
                }
            }
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let action = {
                let slot = MENU.lock().unwrap_or_else(|e| e.into_inner());
                slot.as_ref().and_then(|d| menu_item_at(d, x, y).map(|i| (i, d.main_hwnd)))
            };
            if let Some((i, main_hwnd)) = action {
                hide_menu(hwnd);
                if main_hwnd != 0 {
                    let code = match i {
                        0 => 0usize,
                        1 => 1usize,
                        _ => 3usize,
                    };
                    PostMessageW(main_hwnd as HWND, WM_MENU_ACTION, code as WPARAM, 0);
                }
            }
            0
        }
        WM_ACTIVATE => {
            if loword(wparam) == WA_INACTIVE {
                hide_menu(hwnd);
            }
            0
        }
        WM_KILLFOCUS => {
            hide_menu(hwnd);
            0
        }
        WM_KEYDOWN => {
            if wparam == 0x1B {
                hide_menu(hwnd);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}