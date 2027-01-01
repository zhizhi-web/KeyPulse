//! 应用状态与主窗口消息处理。

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, SetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, UpdateWindow, PAINTSTRUCT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NOTIFYICONDATAW, NOTIFYICONDATAW_0, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, IsIconic, HWND_NOTOPMOST,
    HWND_TOPMOST, KillTimer, LoadCursorW, LoadIconW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, IDC_ARROW,
    IMAGE_ICON, LR_DEFAULTCOLOR, MSG, SC_MAXIMIZE, SC_SIZE, SM_CXSMICON, SM_CYSMICON, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_SHOWNORMAL, WM_CAPTURECHANGED,
    WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SYSCOMMAND,
    WM_TIMER, WM_MOUSEWHEEL, WNDCLASSEXW, HTCLIENT,
};
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::config::{self, Config};
use crate::engine::{
    hold_upper_bound, Engine, Params, STOP_REASON_CURSOR_HIDDEN, STOP_REASON_FOREGROUND_CHANGED, STOP_REASON_NONE,
};
use crate::gfx::{measure_text_logical, Backbuffer, WEIGHT_REGULAR};
use crate::hook::{
    InputHook, MSG_BACK, MSG_CAPTURED, MSG_EMERGENCY, MSG_TOGGLE, SLOT_HOTKEY, SLOT_STOP, SLOT_TARGET,
};
use crate::keycodes::{is_hotkey_allowed, key_name};
use crate::popup::{self, WM_MENU_ACTION, WM_TRAY};
use crate::sound::SoundBank;
use crate::theme::{Palette, LIGHT};
use crate::ui::{self, Hover, Page, Tone, UiState};
use crate::winapi;

const CLASS_NAME: &str = "KeyPulseMain";
const TIMER_ID: usize = 1;
const TRAY_ID: u32 = 1;
const DEFAULT_HINT: &str = "设置已自动保存";
const HINT_ALREADY_WHITELISTED: &str = "该程序已在白名单中";
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_ACTIVATE_INSTANCE: u32 = 0x8015; // WM_APP + 21：重复启动时通知已有实例显示窗口
const WM_XBUTTONUP: u32 = 0x020C;
const PAGE_FADE: Duration = Duration::from_millis(100);

static APP_PTR: AtomicPtr<App> = AtomicPtr::new(null_mut());

struct CaptureState {
    slot: u8,
    deadline: Instant,
}

#[derive(Clone, Copy)]
struct ScrollDrag {
    page: Page,
    grab_offset: f32,
}

pub struct App {
    pub hwnd: HWND,
    hinst: HINSTANCE,
    engine: Engine,
    hook: Option<InputHook>,
    cfg: Config,
    admin: bool,
    pal: &'static Palette,
    page: Page,
    settings_scroll: usize,
    /// 当前白名单项对应的应用名与高清图标缓存（与 cfg.whitelist 一一对应）
    whitelist_visuals: Vec<winapi::AppVisual>,
    /// 与 cfg.whitelist 一一对应的归一化路径键，供运行中列表与前台判断零分配匹配
    whitelist_keys: Vec<String>,
    running_procs: Vec<winapi::RunningProcess>,
    running_scroll: usize,
    /// 运行中程序页下一次自动刷新的时间点
    running_refresh_at: Option<Instant>,
    /// 页面切换交叉淡入：旧帧快照与起始时间（动画可被下一次切换替换）
    transition_from: Option<Vec<u32>>,
    transition_started: Option<Instant>,
    sound: SoundBank,
    scale: f32,
    bb: Option<Backbuffer>,
    visible: bool,
    hover: Option<Hover>,
    hover_hint: bool,
    last_mouse: Option<(i32, i32)>,
    pressed_btn: Option<Hover>,
    pressed_slider: Option<usize>,
    scroll_drag: Option<ScrollDrag>,
    dragging: bool,
    drag_off: (i32, i32),
    capture: Option<CaptureState>,
    hint: String,
    hint_tone: Tone,
    hint_deadline: Option<Instant>,
    last_engine_error: String,
    tray_ok: bool,
    last_tray_running: Option<bool>,
    msg_taskbar_created: u32,
    close_notified: bool,
    exiting: bool,
    dirty: bool,
    save_deadline: Option<Instant>,
    tip_hwnd: HWND,
    menu_hwnd: HWND,
    tip_candidate: Option<String>,
    tip_show_at: Option<Instant>,
    timer_interval: u32,
    started: Instant,
    trimmed: bool,
    /// 本轮运行停止后的空闲起点：空闲满 2 秒回收一次工作集，避免反复启停时私有工作集页面慢慢堆高
    idle_since: Option<Instant>,
    idle_trimmed: bool,
    cleaned: bool,
}

/// 把 Rust 字符串按 UTF-16 截断拷贝进固定长度的 Win32 缓冲区并保证 0 结尾。
fn copy_wide(dst: &mut [u16], text: &str) {
    if dst.is_empty() {
        return;
    }
    let mut n = 0;
    let max = dst.len() - 1;
    for (slot, ch) in dst.iter_mut().take(max).zip(text.encode_utf16()) {
        *slot = ch;
        n += 1;
    }
    dst[n] = 0;
}

impl App {
    fn whitelist_has_key(keys: &[String], key: &str) -> bool {
        !key.is_empty() && keys.iter().any(|k| k == key)
    }

    fn rebuild_whitelist_keys(&mut self) {
        self.whitelist_keys.clear();
        self.whitelist_keys.extend(
            self.cfg
                .whitelist
                .iter()
                .map(|p| config::normalize_path_key(p)),
        );
    }

    fn hit_test_at(&self, lx: f32, ly: f32) -> Option<Hover> {
        let len = self.cfg.whitelist.len();
        let scroll = self.settings_scroll.min(ui::max_whitelist_scroll(len));
        let rlen = self.running_procs.len();
        let rscroll = self.running_scroll.min(ui::max_running_scroll(rlen));
        ui::hit_test(lx, ly, self.scale, self.admin, self.page, len, scroll, rlen, rscroll)
    }

    fn set_hint(&mut self, text: impl Into<String>, tone: Tone, sticky: bool, ttl: Option<Duration>) {
        self.hint = text.into();
        self.hint_tone = tone;
        self.hint_deadline = if sticky { None } else { ttl.map(|d| Instant::now() + d) };
        self.hide_tip_now();
        self.repaint();
    }

    fn set_default_hint(&mut self) {
        self.hint = DEFAULT_HINT.to_string();
        self.hint_tone = Tone::Muted;
        self.hint_deadline = None;
    }

    fn repaint(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.save_deadline = Some(Instant::now() + Duration::from_millis(350));
    }

    fn save_now_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.save_deadline = None;
        if config::save(&self.cfg).is_err() && !self.cleaned {
            self.set_hint(
                "配置保存失败：无法写入程序目录",
                Tone::Danger,
                false,
                Some(Duration::from_secs(5)),
            );
        }
    }

    fn hide_tip_now(&mut self) {
        self.tip_candidate = None;
        self.tip_show_at = None;
        popup::hide_tooltip(self.tip_hwnd);
    }

    /// 清掉悬停/按压/提示框状态，用于隐藏到托盘、最小化、恢复和重复启动激活。
    fn reset_pointer_state(&mut self) {
        let had_capture = self.dragging || self.scroll_drag.is_some() || self.pressed_slider.is_some();
        self.hover = None;
        self.hover_hint = false;
        self.last_mouse = None;
        self.pressed_btn = None;
        self.pressed_slider = None;
        self.scroll_drag = None;
        self.dragging = false;
        if had_capture {
            unsafe {
                ReleaseCapture();
            }
        }
        self.hide_tip_now();
    }

    /// 释放运行中程序页的进程快照与图标缓存（离开页面、最小化或隐藏到托盘时调用）。
    fn clear_running_cache(&mut self) {
        self.running_procs = Vec::new();
        self.running_scroll = 0;
        self.running_refresh_at = None;
    }

    fn refresh_hint_layout(&self, lx: f32, ly: f32) -> bool {
        // 先做便宜的几何判断，光标不在提示区域内时不做 GDI 文字测量
        if lx < ui::HINT_BOX.0 || ly < ui::HINT_BOX.1 || ly > ui::HINT_BOX.1 + ui::HINT_BOX.3 {
            return false;
        }
        let hint_w = ui::hint_text_width(self.scale, self.admin);
        if lx > ui::HINT_BOX.0 + hint_w {
            return false;
        }
        let tw = measure_text_logical(self.scale, &self.hint, 11.5, WEIGHT_REGULAR);
        tw > hint_w + 0.5
    }

    fn tooltip_for_hover(&self, h: Hover) -> String {
        match h {
            Hover::Hero => "点击开始 / 暂停（也可以按全局热键）".to_string(),
            Hover::Settings => match self.page {
                Page::Main => "设置".to_string(),
                Page::Settings => "返回主界面".to_string(),
                Page::Running => "返回设置页".to_string(),
            },
            Hover::Min => "最小化".to_string(),
            Hover::Close => "关闭到托盘（后台继续响应热键）".to_string(),
            Hover::Target => "点击后按下任意键盘键或鼠标键（左/右/中键、侧键 X1/X2）".to_string(),
            Hover::Hotkey => "点击后按下想用作启停的键盘键或鼠标键（中键 / 侧键可用，左键 / 右键不可用）".to_string(),
            Hover::Stop => "连点过程中随时强制停止（按一下生效）；同样不支持鼠标左键 / 右键".to_string(),
            Hover::Slider(0) => "每秒连点次数（1–50 CPS）".to_string(),
            Hover::Slider(1) => "每次按下保持的毫秒数，会自动限制在周期以内".to_string(),
            Hover::Slider(2) => "每一拍的周期在 ±百分比 范围内随机浮动，0 为固定间隔".to_string(),
            Hover::Slider(_) => "按下热键后等待多久开始连点，给你切回游戏的时间".to_string(),
            Hover::Link => "以管理员身份重新启动，管理员权限的游戏/窗口中才能生效".to_string(),
            Hover::SoundToggle => "开启 / 关闭开始与停止提示音".to_string(),
            Hover::StoryToggle => {
                "开启后，仅在鼠标光标显示且启动时的程序位于前台时连点；光标隐藏时自动停止".to_string()
            }
            Hover::WhitelistToggle => "开启后，全局快捷键仅在白名单中的程序位于前台时生效".to_string(),
            Hover::AddFile => "选择一个自定义的 .exe 程序加入白名单".to_string(),
            Hover::AddRunning => "读取当前前台与后台运行中的程序，并从中选择".to_string(),
            Hover::RemoveProgram(idx) => {
                let name = self
                    .cfg
                    .whitelist
                    .get(idx)
                    .map(|p| winapi::short_file_name(p))
                    .unwrap_or("该程序");
                format!("从白名单中移除：{name}")
            }
            Hover::RunningRow(idx) => match self.running_procs.get(idx) {
                Some(proc) => {
                    if Self::whitelist_has_key(&self.whitelist_keys, &proc.key) {
                        format!("已在白名单中：{}", proc.visual.name)
                    } else {
                        format!("点击加入白名单：{}", proc.visual.name)
                    }
                }
                None => "点击加入白名单".to_string(),
            },
            Hover::Scrollbar => String::new(),
        }
    }

    fn current_tip_candidate(&self) -> Option<String> {
        if let Some(h) = self.hover {
            let text = self.tooltip_for_hover(h);
            if !text.is_empty() {
                return Some(text);
            }
            return None;
        }
        if self.hover_hint {
            return Some(self.hint.clone());
        }
        None
    }

    fn arm_tooltip(&mut self) {
        popup::hide_tooltip(self.tip_hwnd);
        self.tip_candidate = self.current_tip_candidate();
        self.tip_show_at = if self.tip_candidate.is_some() && self.pressed_btn.is_none() && self.pressed_slider.is_none() && !self.dragging {
            Some(Instant::now() + Duration::from_millis(650))
        } else {
            None
        };
    }

    fn update_hover(&mut self, lx: f32, ly: f32) {
        let new_hover = self.hit_test_at(lx, ly);
        let new_hint_hover = new_hover.is_none() && self.refresh_hint_layout(lx, ly);
        if new_hover != self.hover || new_hint_hover != self.hover_hint {
            self.hover = new_hover;
            self.hover_hint = new_hint_hover;
            self.arm_tooltip();
            self.repaint();
        }
    }

    fn on_mouse_move(&mut self, lparam: LPARAM) {
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        if self.dragging {
            // 窗口跟随光标移动时，客户区相对坐标可能连续重复；拖拽分支不能做坐标去重。
            self.last_mouse = Some((x, y));
            let mut pt = POINT { x: 0, y: 0 };
            unsafe {
                GetCursorPos(&mut pt);
            }
            winapi::move_window(self.hwnd, pt.x - self.drag_off.0, pt.y - self.drag_off.1);
            return;
        }
        if self.scroll_drag.is_some() {
            // 拖动滚动条期间使用捕获，即使指针移出列表或窗口也持续更新滚动位置
            self.last_mouse = Some((x, y));
            let ly = y as f32 / self.scale;
            self.apply_scroll_drag(ly);
            return;
        }
        // 弹出提示框等窗口显隐时，Windows 会向主窗口补发一次坐标不变的合成 WM_MOUSEMOVE；
        // 若把它当成真实移动，会立刻把刚显示的提示框藏掉并重新计时，导致提示框永远一闪即逝。
        if self.last_mouse == Some((x, y)) {
            return;
        }
        self.last_mouse = Some((x, y));
        let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
        if let Some(si) = self.pressed_slider {
            self.apply_slider(si, lx);
            // 拖动滑块时提示框保持隐藏
            if popup::tooltip_visible() {
                popup::hide_tooltip(self.tip_hwnd);
            }
            return;
        }
        if popup::tooltip_visible() {
            popup::hide_tooltip(self.tip_hwnd);
        }
        let prev_hover = self.hover;
        let prev_hint = self.hover_hint;
        self.update_hover(lx, ly);
        if self.hover == prev_hover && self.hover_hint == prev_hint {
            // 光标在同一控件内移动：重置 650ms 计时；候选文本未变化，无需每帧重新分配。
            self.tip_show_at = if self.tip_candidate.is_some() {
                Some(Instant::now() + Duration::from_millis(650))
            } else {
                None
            };
        }
    }

    fn is_title_drag_region(&self, lx: f32, ly: f32) -> bool {
        if ly > 56.0 {
            return false;
        }
        self.hit_test_at(lx, ly).is_none()
    }

    fn on_lbutton_down(&mut self, lparam: LPARAM) {
        self.hide_tip_now();
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
        if self.is_title_drag_region(lx, ly) {
            unsafe {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                let wr = winapi::window_rect(self.hwnd);
                self.drag_off = (pt.x - wr.left, pt.y - wr.top);
                self.dragging = true;
                SetCapture(self.hwnd);
            }
            return;
        }
        let hit = self.hit_test_at(lx, ly);
        match hit {
            Some(Hover::Slider(i)) => {
                self.pressed_slider = Some(i);
                self.pressed_btn = None;
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.apply_slider(i, lx);
            }
            Some(h) => {
                self.pressed_btn = Some(h);
                self.pressed_slider = None;
                if h == Hover::Scrollbar {
                    if let Some((len, visible, scroll, track_y, gap)) = self.scroll_state(self.page) {
                        if let Some(m) = ui::scroll_metrics(len, visible, scroll, track_y, gap) {
                            let grab = if ly >= m.thumb_y && ly <= m.thumb_y + m.thumb_h {
                                ly - m.thumb_y
                            } else {
                                m.thumb_h * 0.5
                            };
                            self.scroll_drag = Some(ScrollDrag {
                                page: self.page,
                                grab_offset: grab,
                            });
                            unsafe {
                                SetCapture(self.hwnd);
                            }
                            self.apply_scroll_drag(ly);
                        }
                    }
                }
                self.repaint();
            }
            None => {
                self.pressed_btn = None;
            }
        }
    }

    fn on_lbutton_up(&mut self, lparam: LPARAM) {
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
        let was_dragging = self.dragging;
        let was_scroll = self.scroll_drag.take().is_some();
        let was_slider = self.pressed_slider.take();
        if was_dragging || was_slider.is_some() || was_scroll {
            unsafe {
                ReleaseCapture();
            }
        }
        self.dragging = false;
        if was_dragging {
            self.last_mouse = None;
            return;
        }
        if was_scroll || was_slider.is_some() {
            // 松开后按当前光标位置刷新悬停态，避免滑块/滚动条拖动结束时高亮停留在旧控件
            self.pressed_btn = None;
            self.last_mouse = None;
            self.hover = self.hit_test_at(lx, ly);
            self.hover_hint = false;
            self.repaint();
            return;
        }
        let hit = self.hit_test_at(lx, ly);
        let pressed = self.pressed_btn.take();
        if let Some(h) = pressed {
            if hit == Some(h) {
                self.trigger_hover_action(h);
            }
        }
        self.repaint();
    }

    fn trigger_hover_action(&mut self, h: Hover) {
        match h {
            Hover::Hero => self.toggle_run(),
            Hover::Settings => self.on_settings_button(),
            Hover::Min => {
                self.reset_pointer_state();
                unsafe {
                    ShowWindow(self.hwnd, SW_MINIMIZE);
                }
                // 最小化期间不需要离屏帧与进程/白名单图标缓存，恢复时会按需重建
                self.bb = None;
                self.transition_from = None;
                self.transition_started = None;
                self.clear_running_cache();
                if self.page == Page::Settings {
                    self.whitelist_visuals = Vec::new();
                }
                self.update_timer_interval();
            }
            Hover::Close => self.request_close(),
            Hover::Target => self.start_capture(SLOT_TARGET),
            Hover::Hotkey => self.start_capture(SLOT_HOTKEY),
            Hover::Stop => self.start_capture(SLOT_STOP),
            Hover::Slider(_) => {}
            Hover::Link => self.relaunch_as_admin(),
            Hover::SoundToggle => self.toggle_sound(),
            Hover::StoryToggle => self.toggle_story_mode(),
            Hover::WhitelistToggle => self.toggle_whitelist_mode(),
            Hover::AddFile => self.add_whitelist_program(),
            Hover::AddRunning => self.open_running_picker(),
            Hover::RemoveProgram(idx) => self.remove_whitelist_program(idx),
            Hover::RunningRow(idx) => self.pick_running_process(idx),
            Hover::Scrollbar => {}
        }
    }

    // ---------- 内嵌设置页 ----------

    fn sync_whitelist_visuals(&mut self) {
        self.whitelist_visuals = self
            .cfg
            .whitelist
            .iter()
            .map(|p| winapi::AppVisual::from_path(p))
            .collect();
    }

    /// 增量补充新增项的高清图标缓存，避免每添加一个程序就重建整张列表的图标。
    /// 白名单图标只在设置页可见时持有，离开页面或隐藏/最小化即释放。
    fn append_whitelist_visual(&mut self, path: &str) {
        if self.page != Page::Settings {
            return;
        }
        if self.whitelist_visuals.len() + 1 == self.cfg.whitelist.len() {
            self.whitelist_visuals.push(winapi::AppVisual::from_path(path));
        } else {
            self.sync_whitelist_visuals();
        }
    }

    /// 切换页面：抓取当前帧做约 100ms 的交叉淡入（尊重系统“显示动画”设置）。
    fn set_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        if self.page == Page::Running {
            self.clear_running_cache();
        }
        if self.page == Page::Settings && page != Page::Settings {
            self.whitelist_visuals = Vec::new();
        }
        // 先取出旧快照复用它的堆缓冲，避免同一时刻新开一块 1MB 快照造成峰值翻倍
        let mut old_snapshot = self.transition_from.take();
        let animate = winapi::animations_enabled();
        self.transition_from = if animate {
            self.bb.as_ref().and_then(|bb| {
                let mut buf = old_snapshot.take().unwrap_or_default();
                bb.snapshot_into(&mut buf);
                (!buf.is_empty()).then_some(buf)
            })
        } else {
            None
        };
        self.transition_started = if self.transition_from.is_some() {
            Some(Instant::now())
        } else {
            None
        };
        self.page = page;
        if page == Page::Settings {
            self.sync_whitelist_visuals();
        }
        self.update_timer_interval();
        self.repaint();
    }

    fn on_settings_button(&mut self) {
        self.cancel_capture();
        let next = match self.page {
            Page::Main => {
                self.settings_scroll = 0;
                Page::Settings
            }
            Page::Settings => {
                self.settings_scroll = 0;
                Page::Main
            }
            Page::Running => Page::Settings,
        };
        self.reset_pointer_state();
        self.set_page(next);
    }

    /// 鼠标侧后键（XButton1）或鼠标右键返回上一页：运行中 → 设置 → 主页，主页保持不变。
    fn on_mouse_back(&mut self) {
        if self.capture.is_some() || self.page == Page::Main {
            return;
        }
        self.on_settings_button();
    }

    fn toggle_sound(&mut self) {
        self.cfg.sound_enabled = !self.cfg.sound_enabled;
        self.sound.set_enabled(self.cfg.sound_enabled);
        self.mark_dirty();
        if self.cfg.sound_enabled {
            self.set_hint("提示音已开启", Tone::Accent, false, Some(Duration::from_secs(3)));
        } else {
            self.set_hint("提示音已关闭", Tone::Muted, false, Some(Duration::from_secs(3)));
        }
    }

    fn toggle_story_mode(&mut self) {
        if self.engine.is_active() {
            self.set_hint("运行中不能切换剧情模式，请先暂停", Tone::Warn, false, Some(Duration::from_secs(3)));
            return;
        }
        self.cfg.story_mode = !self.cfg.story_mode;
        self.engine.set_story_pid(0);
        self.engine.clear_auto_stop_reason();
        self.mark_dirty();
        if self.cfg.story_mode {
            self.set_hint("剧情模式已开启：请在游戏对话中按热键启动", Tone::Accent, false, Some(Duration::from_secs(4)));
        } else {
            self.set_hint("剧情模式已关闭", Tone::Muted, false, Some(Duration::from_secs(3)));
        }
    }

    /// 把白名单开关与名单同步到钩子线程：白名单开启时，仅白名单前台程序才劫持全局快捷键。
    fn sync_hook_whitelist(&self) {
        if let Some(h) = &self.hook {
            h.set_whitelist(self.cfg.whitelist_enabled, &self.cfg.whitelist);
        }
    }

    fn toggle_whitelist_mode(&mut self) {
        self.cfg.whitelist_enabled = !self.cfg.whitelist_enabled;
        self.sync_hook_whitelist();
        self.mark_dirty();
        if self.cfg.whitelist_enabled {
            if self.cfg.whitelist.is_empty() {
                self.set_hint("白名单模式已开启：请先添加程序", Tone::Warn, false, Some(Duration::from_secs(4)));
            } else {
                self.set_hint("白名单模式已开启", Tone::Accent, false, Some(Duration::from_secs(3)));
            }
        } else {
            self.set_hint("白名单模式已关闭（全局快捷键）", Tone::Muted, false, Some(Duration::from_secs(3)));
        }
    }

    fn add_whitelist_path(&mut self, raw: &str) -> bool {
        let path = raw.trim().trim_matches('"').trim().to_string();
        if path.is_empty() {
            return false;
        }
        let key = config::normalize_path_key(&path);
        if Self::whitelist_has_key(&self.whitelist_keys, &key) {
            self.set_hint(HINT_ALREADY_WHITELISTED, Tone::Warn, false, Some(Duration::from_secs(3)));
            return false;
        }
        self.cfg.whitelist.push(path.clone());
        // 保持与 cfg.whitelist 一一对应，空键不会命中任何程序
        self.whitelist_keys.push(key);
        self.append_whitelist_visual(&path);
        self.sync_hook_whitelist();
        self.settings_scroll = ui::max_whitelist_scroll(self.cfg.whitelist.len());
        self.mark_dirty();
        self.repaint();
        true
    }

    fn add_whitelist_program(&mut self) {
        self.cancel_capture();
        self.hide_tip_now();
        let Some(raw) = winapi::pick_executable(self.hwnd) else {
            return;
        };
        self.reset_pointer_state();
        self.add_whitelist_path(&raw);
    }

    fn open_running_picker(&mut self) {
        self.cancel_capture();
        self.reset_pointer_state();
        self.hide_tip_now();
        self.running_procs = winapi::enumerate_running_processes(Vec::new());
        self.running_scroll = 0;
        self.running_refresh_at = Some(Instant::now() + Duration::from_secs(1));
        self.set_page(Page::Running);
    }

    /// 每 1 秒自动刷新运行中程序并自动排序；按 exe 路径复用已有图标缓存，避免重复提取与句柄抖动。
    fn refresh_running_processes(&mut self) {
        let old_hover = self.hover;
        let old_hover_path = match old_hover {
            Some(Hover::RunningRow(i)) => self.running_procs.get(i).map(|proc| proc.path.clone()),
            _ => None,
        };
        let previous = std::mem::take(&mut self.running_procs);
        self.running_procs = winapi::enumerate_running_processes(previous);
        self.running_scroll = self
            .running_scroll
            .min(ui::max_running_scroll(self.running_procs.len()));
        // 鼠标正悬停/拖动时只更新内容，不打断拖动；自动排序后同一行可能换成另一个程序，悬停对象变化时重算提示
        if self.scroll_drag.is_none() && self.pressed_btn.is_none() {
            if let Some((x, y)) = self.last_mouse {
                let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
                let new_hover = self.hit_test_at(lx, ly);
                let new_hover_path = match new_hover {
                    Some(Hover::RunningRow(i)) => self.running_procs.get(i).map(|proc| proc.path.as_str()),
                    _ => None,
                };
                if new_hover != old_hover || old_hover_path.as_deref() != new_hover_path {
                    self.hover = new_hover;
                    self.hover_hint = false;
                    self.arm_tooltip();
                }
            }
        }
        self.repaint();
    }

    fn pick_running_process(&mut self, idx: usize) {
        let Some((path, key)) = self
            .running_procs
            .get(idx)
            .map(|proc| (proc.path.clone(), proc.key.clone()))
        else {
            return;
        };
        if Self::whitelist_has_key(&self.whitelist_keys, &key) {
            self.set_hint(HINT_ALREADY_WHITELISTED, Tone::Warn, false, Some(Duration::from_secs(3)));
            return;
        }
        self.add_whitelist_path(&path);
        // 留在运行中程序页，方便连续添加多个程序；只刷新当前悬停与提示状态
        self.hide_tip_now();
        if let Some((x, y)) = self.last_mouse {
            let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
            self.hover = self.hit_test_at(lx, ly);
            self.hover_hint = false;
            self.arm_tooltip();
        }
        self.repaint();
    }

    fn remove_whitelist_program(&mut self, idx: usize) {
        if idx >= self.cfg.whitelist.len() {
            return;
        }
        let _ = self.cfg.whitelist.remove(idx);
        if idx < self.whitelist_keys.len() {
            self.whitelist_keys.remove(idx);
        } else {
            self.rebuild_whitelist_keys();
        }
        self.sync_hook_whitelist();
        if self.page == Page::Settings {
            if idx < self.whitelist_visuals.len() {
                self.whitelist_visuals.remove(idx);
            }
            if self.whitelist_visuals.len() != self.cfg.whitelist.len() {
                self.sync_whitelist_visuals();
            }
        }
        let max_scroll = ui::max_whitelist_scroll(self.cfg.whitelist.len());
        self.settings_scroll = self.settings_scroll.min(max_scroll);
        self.hover = None;
        self.hover_hint = false;
        self.hide_tip_now();
        self.mark_dirty();
        self.repaint();
    }

    fn scroll_state(&self, page: Page) -> Option<(usize, usize, usize, f32, f32)> {
        match page {
            Page::Settings => Some((
                self.cfg.whitelist.len(),
                ui::VISIBLE_ROWS,
                self.settings_scroll
                    .min(ui::max_whitelist_scroll(self.cfg.whitelist.len())),
                ui::LIST_Y,
                ui::ROW_GAP,
            )),
            Page::Running => Some((
                self.running_procs.len(),
                ui::RUNNING_VISIBLE_ROWS,
                self.running_scroll
                    .min(ui::max_running_scroll(self.running_procs.len())),
                ui::RUNNING_LIST_Y,
                ui::RUNNING_ROW_GAP,
            )),
            Page::Main => None,
        }
    }

    fn apply_scroll_drag(&mut self, ly: f32) {
        let Some(drag) = self.scroll_drag else {
            return;
        };
        let Some((len, visible, scroll, track_y, gap)) = self.scroll_state(drag.page) else {
            return;
        };
        let Some(m) = ui::scroll_metrics(len, visible, scroll, track_y, gap) else {
            return;
        };
        if m.travel <= 0.0 || m.max_scroll == 0 {
            return;
        }
        let rel = ((ly - drag.grab_offset - m.track_y) / m.travel).clamp(0.0, 1.0);
        let next = (rel * m.max_scroll as f32).round() as usize;
        let changed = match drag.page {
            Page::Settings => {
                if self.settings_scroll != next {
                    self.settings_scroll = next;
                    true
                } else {
                    false
                }
            }
            Page::Running => {
                if self.running_scroll != next {
                    self.running_scroll = next;
                    true
                } else {
                    false
                }
            }
            Page::Main => false,
        };
        if changed {
            self.hide_tip_now();
            self.repaint();
        }
    }

    fn on_mouse_wheel(&mut self, wparam: WPARAM) {
        let (len, visible, is_running) = match self.page {
            Page::Settings => (self.cfg.whitelist.len(), ui::VISIBLE_ROWS, false),
            Page::Running => (self.running_procs.len(), ui::RUNNING_VISIBLE_ROWS, true),
            Page::Main => return,
        };
        let delta = ((wparam >> 16) & 0xFFFF) as i16;
        if delta == 0 {
            return;
        }
        let max_scroll = len.saturating_sub(visible);
        if max_scroll == 0 {
            return;
        }
        let old = if is_running {
            self.running_scroll.min(max_scroll)
        } else {
            self.settings_scroll.min(max_scroll)
        };
        let next = if delta > 0 {
            old.saturating_sub(1)
        } else {
            (old + 1).min(max_scroll)
        };
        if next == old {
            return;
        }
        if is_running {
            self.running_scroll = next;
        } else {
            self.settings_scroll = next;
        }
        self.hide_tip_now();
        if let Some((x, y)) = self.last_mouse {
            let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
            self.hover = self.hit_test_at(lx, ly);
            self.hover_hint = false;
            self.arm_tooltip();
        }
        self.repaint();
    }

    // ---------- 滑块 ----------

    fn apply_slider(&mut self, i: usize, lx: f32) {
        let ratio = ((lx - (ui::SLIDER_X + 10.0)) / (ui::SLIDER_W - 20.0)).clamp(0.0, 1.0);
        let cfg = &mut self.cfg;
        match i {
            0 => {
                cfg.cps = (1.0 + ratio * 49.0).round() as i32;
                cfg.cps = cfg.cps.clamp(1, 50);
                let upper = hold_upper_bound(cfg.cps as f32);
                cfg.hold_ms = cfg.hold_ms.clamp(1, upper);
            }
            1 => {
                let upper = hold_upper_bound(cfg.cps as f32);
                cfg.hold_ms = (1.0 + ratio * (upper as f32 - 1.0)).round() as i32;
                cfg.hold_ms = cfg.hold_ms.clamp(1, upper);
            }
            2 => {
                cfg.jitter_pct = (ratio * 50.0).round() as i32;
                cfg.jitter_pct = cfg.jitter_pct.clamp(0, 50);
            }
            _ => {
                let ticks = (ratio * 50.0).round() as i32;
                cfg.delay_s = ticks.clamp(0, 50) as f64 * 0.1;
            }
        }
        self.engine.set_params(Params::from_config(&self.cfg));
        self.mark_dirty();
        self.repaint();
    }

    // ---------- 捕获 ----------

    fn cancel_capture(&mut self) {
        if self.capture.take().is_some() {
            if let Some(h) = &self.hook {
                h.cancel_capture();
            }
            self.update_timer_interval();
        }
    }

    fn start_capture(&mut self, slot: u8) {
        if self.engine.is_active() {
            self.set_hint("运行中不能修改键位，请先暂停", Tone::Warn, true, None);
            return;
        }
        if self.hook.is_none() {
            self.set_hint("全局钩子不可用，无法捕获按键", Tone::Danger, true, None);
            return;
        }
        // 与旧版一致：若已有捕获在进行，先结束它再开始新的捕获
        self.cancel_capture();
        if let Some(h) = &self.hook {
            h.begin_capture(slot);
        }
        self.capture = Some(CaptureState { slot, deadline: Instant::now() + Duration::from_secs(6) });
        self.hint = "请按下新按键（键盘或鼠标）".to_string();
        self.hint_tone = Tone::Accent;
        self.hint_deadline = None;
        self.hide_tip_now();
        self.update_timer_interval();
        self.repaint();
    }

    fn apply_captured_key(&mut self, slot: u8, key: u32) {
        // 槽位不匹配的陈旧消息不能清掉当前正在进行的捕获
        if self.capture.as_ref().is_none_or(|c| c.slot != slot) {
            return;
        }
        self.capture = None;
        // 捕获结束立即恢复定时器间隔，否则冲突/非法键等提前返回路径会多等一个 tick
        self.update_timer_interval();
        if slot == SLOT_HOTKEY || slot == SLOT_STOP {
            if !is_hotkey_allowed(key) {
                self.set_hint("鼠标左/右键会吞掉点击，不能设为热键", Tone::Warn, true, None);
                return;
            }
        }
        let conflict: Option<&'static str> = match slot {
            SLOT_TARGET => {
                if key == self.cfg.hotkey {
                    Some("连点按键不能与启停热键相同")
                } else if key == self.cfg.stop_key {
                    Some("连点按键不能与紧急停止键相同")
                } else {
                    None
                }
            }
            SLOT_HOTKEY => {
                if key == self.cfg.stop_key {
                    Some("启停热键不能与紧急停止键相同")
                } else if key == self.cfg.target {
                    Some("启停热键不能与连点按键相同")
                } else {
                    None
                }
            }
            _ => {
                if key == self.cfg.hotkey {
                    Some("紧急停止键不能与启停热键相同")
                } else if key == self.cfg.target {
                    Some("紧急停止键不能与连点按键相同")
                } else {
                    None
                }
            }
        };
        if let Some(msg) = conflict {
            self.set_hint(msg, Tone::Warn, false, Some(Duration::from_secs(4)));
            return;
        }
        let label = match slot {
            SLOT_TARGET => {
                self.cfg.target = key;
                "连点按键"
            }
            SLOT_HOTKEY => {
                self.cfg.hotkey = key;
                "启动 / 暂停"
            }
            _ => {
                self.cfg.stop_key = key;
                "紧急停止"
            }
        };
        if let Some(h) = &self.hook {
            h.set_hotkeys(self.cfg.hotkey, self.cfg.stop_key);
        }
        self.engine.set_params(Params::from_config(&self.cfg));
        self.mark_dirty();
        self.set_hint(
            format!("已设置「{label}」：{}", key_name(key)),
            Tone::Accent,
            false,
            Some(Duration::from_secs(4)),
        );
    }

    // ---------- 连点控制 ----------

    fn start_run(&mut self) {
        self.cancel_capture();
        let story_pid = if self.cfg.story_mode {
            if !winapi::cursor_is_visible() {
                self.set_hint(
                    "未检测到鼠标光标，请先进入剧情对话后再启动",
                    Tone::Warn,
                    false,
                    Some(Duration::from_secs(4)),
                );
                return;
            }
            if winapi::foreground_is_self_process() {
                self.set_hint(
                    "请先切换到游戏窗口，再按热键启动剧情模式",
                    Tone::Warn,
                    false,
                    Some(Duration::from_secs(4)),
                );
                return;
            }
            let pid = winapi::foreground_pid();
            if pid == 0 {
                self.set_hint("未找到前台游戏窗口，请切换到游戏后重试", Tone::Warn, false, Some(Duration::from_secs(4)));
                return;
            }
            pid
        } else {
            0
        };
        self.engine.set_story_pid(story_pid);
        self.engine.clear_auto_stop_reason();
        self.engine.set_params(Params::from_config(&self.cfg));
        let prev_error = std::mem::take(&mut self.last_engine_error);
        if self.engine.start() {
            self.sound.play_start(self.cfg.sound_enabled);
            // 本次运行开始，作废上一轮停止后的空闲回收计时
            self.idle_since = None;
            self.idle_trimmed = false;
            // 上一次引擎报错后本次启动成功：清掉粘在底栏的旧错误提示
            if !prev_error.is_empty() && self.hint == prev_error && self.hint_deadline.is_none() {
                self.set_default_hint();
            }
        } else {
            self.set_hint("连点引擎启动失败", Tone::Warn, false, Some(Duration::from_secs(4)));
        }
        self.update_tray_tip();
        self.update_timer_interval();
        self.repaint();
    }

    fn stop_run(&mut self) {
        let was_active = self.engine.is_active();
        self.engine.stop_and_wait();
        self.engine.set_story_pid(0);
        self.engine.clear_auto_stop_reason();
        if was_active {
            self.sound.play_stop(self.cfg.sound_enabled);
        }
        self.idle_since = Some(Instant::now());
        self.idle_trimmed = false;
        self.update_tray_tip();
        self.check_engine_error();
        self.update_timer_interval();
        self.repaint();
    }

    fn toggle_run(&mut self) {
        if self.engine.is_active() {
            self.stop_run();
        } else {
            self.start_run();
        }
    }

    fn foreground_is_whitelisted(&self) -> bool {
        match winapi::foreground_exe_path() {
            Some(path) => {
                let key = config::normalize_path_key(&path);
                Self::whitelist_has_key(&self.whitelist_keys, &key)
            }
            None => false,
        }
    }

    /// 全局热键启停：白名单开启时，仅白名单前台程序劫持快捷键；其它程序保持原系统逻辑。
    /// KeyPulse 自身在前台时三处（钩子层 + 此处）统一免疫所有全局快捷键。
    fn on_hotkey_toggle(&mut self) {
        if winapi::foreground_is_self_process() {
            return;
        }
        if self.cfg.whitelist_enabled && !self.foreground_is_whitelisted() {
            return;
        }
        if self.engine.is_active() {
            self.stop_run();
            return;
        }
        self.start_run();
    }

    fn emergency_stop(&mut self) {
        if winapi::foreground_is_self_process() {
            return;
        }
        if self.cfg.whitelist_enabled && !self.foreground_is_whitelisted() {
            return;
        }
        if self.engine.is_active() {
            self.cancel_capture();
            self.engine.stop_and_wait();
            self.engine.set_story_pid(0);
            self.engine.clear_auto_stop_reason();
            self.sound.play_stop(self.cfg.sound_enabled);
            self.idle_since = Some(Instant::now());
            self.idle_trimmed = false;
            self.update_tray_tip();
            self.set_hint("已紧急停止", Tone::Warn, false, Some(Duration::from_secs(4)));
        } else {
            self.set_hint("当前未在连点", Tone::Muted, false, Some(Duration::from_secs(3)));
        }
        self.update_timer_interval();
        self.repaint();
    }

    fn check_engine_error(&mut self) {
        match self.engine.last_error() {
            Some(err) => {
                if self.last_engine_error != err && !self.engine.is_active() {
                    self.last_engine_error = err.clone();
                    self.set_hint(err, Tone::Warn, true, None);
                }
            }
            None => {
                self.last_engine_error.clear();
            }
        }
    }

    /// 剧情模式因光标隐藏或切换前台程序自动停止后，同步更新界面提示、音效与托盘状态。
    fn check_story_auto_stop(&mut self) {
        let reason = self.engine.auto_stop_reason();
        if reason == STOP_REASON_NONE || self.engine.is_active() {
            return;
        }
        self.engine.clear_auto_stop_reason();
        self.engine.set_story_pid(0);
        self.sound.play_stop(self.cfg.sound_enabled);
        self.idle_since = Some(Instant::now());
        self.idle_trimmed = false;
        let (text, tone) = match reason {
            STOP_REASON_CURSOR_HIDDEN => ("剧情对话结束，已自动停止", Tone::Accent),
            STOP_REASON_FOREGROUND_CHANGED => ("已切换到其他窗口，剧情模式已停止", Tone::Warn),
            _ => ("剧情模式已自动停止", Tone::Muted),
        };
        self.update_tray_tip();
        self.set_hint(text, tone, false, Some(Duration::from_secs(4)));
        self.update_timer_interval();
        self.repaint();
    }

    fn relaunch_as_admin(&mut self) {
        self.save_now_if_dirty();
        if winapi::relaunch_as_admin() {
            self.exiting = true;
            self.exit_app();
        } else {
            self.set_hint("无法以管理员身份重启（已取消授权？）", Tone::Danger, false, Some(Duration::from_secs(4)));
        }
    }

    // ---------- 关闭 / 托盘 ----------

    fn request_close(&mut self) {
        if self.exiting {
            return;
        }
        self.save_now_if_dirty();
        self.cancel_capture();
        if self.tray_ok {
            self.reset_pointer_state();
            popup::hide_menu(self.menu_hwnd);
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
            // 隐藏到托盘后释放离屏帧与进程/白名单图标缓存，常驻内存只保留状态与轻量对象
            self.bb = None;
            self.transition_from = None;
            self.transition_started = None;
            self.clear_running_cache();
            if self.page == Page::Settings {
                self.whitelist_visuals = Vec::new();
            }
            // 每次进程启动后，仅第一次关闭到托盘弹 Windows 通知
            if !self.close_notified {
                self.close_notified = true;
                self.show_balloon();
            }
            self.update_timer_interval();
        } else {
            self.exiting = true;
            self.exit_app();
        }
    }

    fn restore_window(&mut self) {
        self.reset_pointer_state();
        popup::hide_menu(self.menu_hwnd);
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            // 置顶再取消置顶，避免从后台恢复时只闪任务栏却压不到前台
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            SetWindowPos(
                self.hwnd,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            SetForegroundWindow(self.hwnd);
        }
        self.visible = true;
        if self.page == Page::Settings && self.whitelist_visuals.len() != self.cfg.whitelist.len() {
            self.sync_whitelist_visuals();
        }
        self.update_timer_interval();
        self.repaint();
    }

    fn on_dpi_changed(&mut self, wparam: WPARAM, lparam: LPARAM) {
        let dpi = (wparam & 0xFFFF) as u32;
        let new_scale = if dpi >= 48 {
            dpi as f32 / 96.0
        } else {
            winapi::dpi_scale_for_window(self.hwnd)
        };
        if (new_scale - self.scale).abs() < 0.001 {
            return;
        }
        self.hide_tip_now();
        popup::hide_menu(self.menu_hwnd);
        self.reset_pointer_state();
        self.transition_from = None;
        self.transition_started = None;
        self.scale = new_scale;
        self.bb = None;
        let (ww, wh) = ui::window_size(new_scale);
        let (x, y) = if lparam != 0 {
            let r = unsafe { &*(lparam as *const RECT) };
            (r.left, r.top)
        } else {
            let r = winapi::window_rect(self.hwnd);
            (r.left, r.top)
        };
        unsafe {
            SetWindowPos(self.hwnd, null_mut(), x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.update_timer_interval();
        self.repaint();
    }

    fn exit_app(&mut self) {
        self.exiting = true;
        self.save_now_if_dirty();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }

    fn tray_nid_base(&self) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ID;
        nid
    }

    fn tray_tip_text(&self) -> String {
        if self.engine.is_active() {
            "KeyPulse 连点器 · 运行中".to_string()
        } else {
            "KeyPulse 连点器 · 待机中".to_string()
        }
    }

    fn setup_tray(&mut self) {
        let icon = unsafe { LoadIconW(self.hinst, 1 as *const u16) };
        if icon.is_null() {
            self.tray_ok = false;
            return;
        }
        let mut nid = self.tray_nid_base();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = icon;
        copy_wide(&mut nid.szTip, &self.tray_tip_text());
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
        // 已有托盘图标时，Explorer 广播 TaskbarCreated 的重复 NIM_ADD 可能失败，此时保留可用状态
        if ok || !self.tray_ok {
            self.tray_ok = ok;
        }
        if self.tray_ok {
            self.last_tray_running = Some(self.engine.is_active());
        }
    }

    /// Explorer 重启（TaskbarCreated 广播）后重新挂回托盘图标。
    fn on_taskbar_created(&mut self) {
        self.last_tray_running = None;
        self.setup_tray();
        self.update_tray_tip();
    }

    fn update_tray_tip(&mut self) {
        if !self.tray_ok {
            return;
        }
        let running = self.engine.is_active();
        if self.last_tray_running == Some(running) {
            return;
        }
        self.last_tray_running = Some(running);
        let mut nid = self.tray_nid_base();
        nid.uFlags = NIF_TIP;
        copy_wide(&mut nid.szTip, &self.tray_tip_text());
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn show_balloon(&self) {
        if !self.tray_ok {
            return;
        }
        let mut nid = self.tray_nid_base();
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        nid.Anonymous = NOTIFYICONDATAW_0 { uTimeout: 3500 };
        copy_wide(&mut nid.szInfoTitle, "KeyPulse 仍在后台运行");
        let hk = key_name(self.cfg.hotkey);
        let body = if self.cfg.whitelist_enabled {
            if self.cfg.whitelist.is_empty() {
                format!("白名单模式已开启但名单为空，{hk} 暂不生效。右键托盘图标可退出。")
            } else {
                format!("白名单模式已开启（{hk} 仅在白名单程序前台时生效）。右键托盘图标可退出。")
            }
        } else {
            format!("全局热键依然生效（{hk} 启停）。右键托盘图标可退出。")
        };
        copy_wide(&mut nid.szInfo, &body);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn show_tray_menu(&mut self) {
        let mut pt = POINT { x: 0, y: 0 };
        unsafe {
            GetCursorPos(&mut pt);
        }
        self.hide_tip_now();
        let menu_scale = winapi::dpi_scale_at_point(pt.x, pt.y);
        popup::show_menu(self.menu_hwnd, self.pal, menu_scale, self.engine.is_active(), pt.x, pt.y);
    }

    // ---------- 定时器 / tick ----------

    fn update_timer_interval(&mut self) {
        let on_screen = self.visible && unsafe { IsIconic(self.hwnd) == 0 };
        let active = self.engine.is_active() || self.capture.is_some();
        let interval: u32 = if self.transition_started.is_some() && on_screen {
            16
        } else if active && on_screen {
            50
        } else if on_screen && self.page == Page::Running {
            100
        } else if on_screen {
            250
        } else {
            1000
        };
        if self.timer_interval != interval {
            self.timer_interval = interval;
            unsafe {
                KillTimer(self.hwnd, TIMER_ID);
                SetTimer(self.hwnd, TIMER_ID, interval, None);
            }
        }
    }

    fn on_tick(&mut self) {
        let now = Instant::now();
        let iconic = self.visible && unsafe { IsIconic(self.hwnd) != 0 };
        if iconic {
            // 任务栏/系统最小化也要释放重内存；恢复时由 WM_PAINT 与刷新逻辑重建
            if self.bb.is_some() {
                self.bb = None;
            }
            if self.transition_started.is_some() || self.transition_from.is_some() {
                self.transition_from = None;
                self.transition_started = None;
            }
            if !self.running_procs.is_empty() {
                self.clear_running_cache();
            }
            if self.page == Page::Settings && !self.whitelist_visuals.is_empty() {
                self.whitelist_visuals = Vec::new();
            }
        }
        // 页面切换交叉淡入：约 100ms 内每帧重绘，结束后恢复常规定时器间隔
        if let Some(start) = self.transition_started {
            if now.duration_since(start) >= PAGE_FADE {
                self.transition_started = None;
                self.transition_from = None;
                self.update_timer_interval();
            }
            self.repaint();
        }
        // 启动 800ms 后回收一次工作集
        if !self.trimmed && now.duration_since(self.started) >= Duration::from_millis(800) {
            self.trimmed = true;
            winapi::set_working_set_small();
        }
        // 捕获超时
        if let Some(cap) = &self.capture {
            if now >= cap.deadline {
                self.capture = None;
                if let Some(h) = &self.hook {
                    h.cancel_capture();
                }
                self.set_hint("已取消：等待超时", Tone::Warn, false, Some(Duration::from_secs(4)));
            }
        }
        // 提示超时恢复默认
        if let Some(dl) = self.hint_deadline {
            if now >= dl {
                self.set_default_hint();
                if self.hover_hint {
                    self.hover_hint = false;
                    self.arm_tooltip();
                }
                self.repaint();
            }
        }
        // 引擎错误 / 剧情模式自动停止
        self.check_story_auto_stop();
        self.check_engine_error();
        // 运行中程序页：每 1 秒自动刷新并自动排序（最小化/托盘/按下拖动期间暂停，避免无效枚举或选错行）
        if self.page == Page::Running
            && self.visible
            && !iconic
            && self.pressed_btn.is_none()
            && self.scroll_drag.is_none()
            && !self.dragging
        {
            if self.running_refresh_at.is_none_or(|t| now >= t) {
                self.running_refresh_at = Some(now + Duration::from_secs(1));
                self.refresh_running_processes();
            }
        }
        // 停止连点后空闲满 2 秒回收一次工作集：不改变逻辑内存（提交量），
        // 只把已驻留但暂时不用的页面还给系统，避免任务管理器里的私有工作集随启停次数缓慢抬升
        if self.engine.is_active() || self.capture.is_some() {
            self.idle_since = None;
            self.idle_trimmed = false;
        } else if let Some(since) = self.idle_since {
            if !self.idle_trimmed && now.duration_since(since) >= Duration::from_secs(2) {
                self.idle_trimmed = true;
                winapi::set_working_set_small();
            }
        }
        // 防抖保存
        if let Some(dl) = self.save_deadline {
            if now >= dl {
                self.save_now_if_dirty();
            }
        }
        // 提示框 650ms 延迟显示
        if !popup::tooltip_visible() {
            if let Some(at) = self.tip_show_at {
                if now >= at
                    && self.pressed_btn.is_none()
                    && self.pressed_slider.is_none()
                    && !self.dragging
                {
                    if let Some(text) = self.tip_candidate.clone() {
                        if self.current_tip_candidate().as_deref() == Some(text.as_str()) {
                            popup::show_tooltip(self.tip_hwnd, &text, self.pal, self.scale);
                        } else {
                            // 候选文本已过期，清掉避免每个 tick 重复生成
                            self.tip_candidate = None;
                            self.tip_show_at = None;
                        }
                    }
                }
            }
        }
        // 托盘提示随运行状态变化
        self.update_tray_tip();
        // 自适应定时器 & 运行中刷新计数
        self.update_timer_interval();
        if (self.engine.is_active() || self.capture.is_some()) && self.visible && !iconic {
            self.repaint();
        }
    }

    // ---------- 绘制 ----------

    fn paint(&mut self) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(self.hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w > 0 && h > 0 {
                let need_new = match &self.bb {
                    Some(bb) => bb.w != w || bb.h != h,
                    None => true,
                };
                if need_new {
                    self.bb = Backbuffer::new(w, h);
                }
                if let Some(bb) = &self.bb {
                    let st = self.build_ui_state();
                    ui::draw_main(bb, &st);
                    // 页面切换：新页帧与旧帧快照按进度混合（ease-out 更快抵达新页）
                    if let Some(start) = self.transition_started {
                        let t = start.elapsed().as_secs_f32() / PAGE_FADE.as_secs_f32();
                        if t < 1.0 {
                            if let Some(previous) = &self.transition_from {
                                let eased = 1.0 - (1.0 - t).powi(3);
                                bb.blend_snapshot(previous, eased);
                            }
                        }
                    }
                    bb.present_to(hdc);
                }
            }
            EndPaint(self.hwnd, &mut ps);
        }
    }

    fn build_ui_state(&self) -> UiState<'_> {
        let capture_slot = self.capture.as_ref().map(|c| c.slot);
        let capture_remaining = match &self.capture {
            Some(c) => c.deadline.saturating_duration_since(Instant::now()).as_secs_f32(),
            None => 0.0,
        };
        UiState {
            pal: self.pal,
            scale: self.scale,
            cfg: &self.cfg,
            page: self.page,
            state: self.engine.state(),
            count: self.engine.count(),
            remaining_delay: self.engine.remaining_delay(),
            hint: &self.hint,
            hint_tone: self.hint_tone,
            admin: self.admin,
            capture_slot,
            capture_remaining,
            hover: self.hover,
            pressed: self.pressed_btn.or(self.pressed_slider.map(Hover::Slider)),
            whitelist_scroll: self.settings_scroll.min(ui::max_whitelist_scroll(self.cfg.whitelist.len())),
            whitelist_visuals: &self.whitelist_visuals,
            whitelist_keys: &self.whitelist_keys,
            running: &self.running_procs,
            running_scroll: self.running_scroll.min(ui::max_running_scroll(self.running_procs.len())),
        }
    }

    // ---------- 消息处理 ----------

    fn on_message(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if self.msg_taskbar_created != 0 && msg == self.msg_taskbar_created {
            self.on_taskbar_created();
            return 0;
        }
        match msg {
            WM_PAINT => {
                self.paint();
                0
            }
            WM_TIMER => {
                if wparam == TIMER_ID {
                    self.on_tick();
                }
                0
            }
            WM_MOUSEMOVE => {
                self.on_mouse_move(lparam);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    TrackMouseEvent(&mut tme);
                }
                0
            }
            WM_MOUSELEAVE => {
                // 拖动滚动条/拖动窗口期间使用鼠标捕获，移出窗口仍要继续跟踪，不能终止拖动或丢捕获
                if self.scroll_drag.is_some() || self.dragging {
                    return 0;
                }
                self.last_mouse = None;
                self.dragging = false;
                self.hover = None;
                self.hover_hint = false;
                self.pressed_btn = None;
                if self.pressed_slider.is_none() {
                    self.hide_tip_now();
                }
                self.repaint();
                0
            }
            WM_CAPTURECHANGED => {
                self.dragging = false;
                self.scroll_drag = None;
                self.last_mouse = None;
                self.pressed_btn = None;
                self.pressed_slider = None;
                self.repaint();
                0
            }
            WM_ACTIVATE_INSTANCE => {
                // 重复启动本程序：无论当前是正常显示、最小化还是隐藏在托盘，都直接拉起主窗口
                self.restore_window();
                0
            }
            WM_DPICHANGED => {
                self.on_dpi_changed(wparam, lparam);
                0
            }
            WM_LBUTTONDOWN => {
                self.on_lbutton_down(lparam);
                0
            }
            WM_LBUTTONUP => {
                self.on_lbutton_up(lparam);
                0
            }
            WM_MOUSEWHEEL => {
                self.on_mouse_wheel(wparam);
                0
            }
            WM_XBUTTONUP => {
                // 钩子未接管时的兜底：鼠标后退侧键（XButton1）返回上一页
                if ((wparam >> 16) & 0xFFFF) == 1 {
                    self.on_mouse_back();
                }
                0
            }
            WM_RBUTTONUP => {
                // 钩子未接管时的兜底：鼠标右键返回上一页
                self.on_mouse_back();
                0
            }
            WM_CLOSE => {
                self.request_close();
                0
            }
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => {
                if wparam != 0 {
                    self.save_now_if_dirty();
                }
                0
            }
            WM_TRAY => {
                let ev = (lparam as u32) & 0xFFFF;
                match ev {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => self.restore_window(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => self.show_tray_menu(),
                    _ => {}
                }
                0
            }
            WM_MENU_ACTION => {
                match wparam {
                    0 => self.restore_window(),
                    1 => self.toggle_run(),
                    3 => self.exit_app(),
                    _ => {}
                }
                0
            }
            MSG_TOGGLE => {
                self.on_hotkey_toggle();
                0
            }
            MSG_EMERGENCY => {
                self.emergency_stop();
                0
            }
            MSG_CAPTURED => {
                self.apply_captured_key(wparam as u8, lparam as u32);
                0
            }
            MSG_BACK => {
                self.on_mouse_back();
                0
            }
            WM_DESTROY => {
                self.cleanup();
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn cleanup(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        self.save_now_if_dirty();
        SoundBank::stop_playback();
        // 停止引擎与钩子
        self.engine.stop_and_wait();
        if let Some(mut h) = self.hook.take() {
            h.shutdown();
        }
        popup::hide_tooltip(self.tip_hwnd);
        popup::hide_menu(self.menu_hwnd);
        // 移除托盘图标
        if self.tray_ok {
            let mut nid = self.tray_nid_base();
            nid.uFlags = 0;
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.tray_ok = false;
        }
        unsafe {
            KillTimer(self.hwnd, TIMER_ID);
            if !self.tip_hwnd.is_null() {
                DestroyWindow(self.tip_hwnd);
                self.tip_hwnd = null_mut();
            }
            if !self.menu_hwnd.is_null() {
                DestroyWindow(self.menu_hwnd);
                self.menu_hwnd = null_mut();
            }
            PostQuitMessage(0);
        }
    }
}

unsafe extern "system" fn main_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCCALCSIZE => {
            if wparam != 0 {
                return 0;
            }
        }
        WM_NCHITTEST => return HTCLIENT as LRESULT,
        WM_SYSCOMMAND => {
            let cmd = (wparam & 0xFFF0) as u32;
            if cmd == SC_SIZE || cmd == SC_MAXIMIZE {
                return 0;
            }
        }
        _ => {}
    }
    let ptr = APP_PTR.load(Ordering::Acquire);
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = &mut *ptr;
    app.on_message(hwnd, msg, wparam, lparam)
}

fn register_main_class(hinstance: HINSTANCE) -> bool {
    let class_w = winapi::wide(CLASS_NAME);
    unsafe {
        let big = LoadIconW(hinstance, 1 as *const u16);
        let sm = LoadImageW(
            hinstance,
            1 as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(main_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: big,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_w.as_ptr(),
            hIconSm: sm,
        };
        RegisterClassExW(&wc) != 0
    }
}

/// 单实例互斥量名与旧版一致。
/// 普通重复启动：发现已有实例且主窗口已存在时立刻返回 Err，由调用方激活已有窗口后静默退出；
/// 若对方还在启动中（互斥量存在但窗口尚未创建），短暂重试等待窗口出现。
/// 「以管理员身份重启」（replace_mode）时旧进程尚未完全退出，只等待互斥量释放，不能激活旧实例。
pub fn acquire_single_instance(replace_mode: bool) -> Result<isize, ()> {
    let name = winapi::wide("Local\\KeyPulse.AutoClicker.SingleInstance");
    let class_w = winapi::wide(CLASS_NAME);
    let deadline = Instant::now() + Duration::from_millis(if replace_mode { 5000 } else { 1500 });
    loop {
        unsafe {
            SetLastError(0);
            let h = CreateMutexW(null(), 1, name.as_ptr());
            if h.is_null() {
                // 创建失败不阻塞启动
                return Ok(0);
            }
            if GetLastError() != 183 {
                // 非 ERROR_ALREADY_EXISTS：本进程成为唯一实例
                return Ok(h as isize);
            }
            CloseHandle(h);
        }
        if !replace_mode {
            let hwnd = unsafe { FindWindowW(class_w.as_ptr(), null()) };
            if !hwnd.is_null() {
                return Err(());
            }
        }
        if Instant::now() >= deadline {
            return Err(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 通知已运行实例把主窗口拉起（正常显示、最小化、隐藏到托盘都统一恢复并置前），不弹任何提示框。
pub fn activate_existing_instance() -> bool {
    let class_w = winapi::wide(CLASS_NAME);
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        let hwnd = unsafe { FindWindowW(class_w.as_ptr(), null()) };
        if !hwnd.is_null() {
            let mut pid: u32 = 0;
            let posted = unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid != 0 {
                    AllowSetForegroundWindow(pid);
                }
                PostMessageW(hwnd, WM_ACTIVATE_INSTANCE, 0, 0) != 0
            };
            if posted {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 创建并显示主窗口，进入消息循环，退出后释放资源。
pub fn run(hinstance: HINSTANCE, show_cmd: i32) {
    if !register_main_class(hinstance) {
        return;
    }
    let cfg = config::load();
    let admin = winapi::is_admin();
    let pal = &LIGHT;
    let init_scale = winapi::dpi_scale();
    let (init_ww, init_wh) = ui::window_size(init_scale);
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cursor);
    }
    let area = winapi::work_area_at(cursor.x, cursor.y);
    let init_wx = area.left + ((area.right - area.left - init_ww) / 2).max(0);
    let init_wy = area.top + ((area.bottom - area.top - init_wh) / 2).max(0);
    let class_w = winapi::wide(CLASS_NAME);
    let title_w = winapi::wide("KeyPulse");
    // WS_OVERLAPPEDWINDOW：保留 CAPTION|THICKFRAME 让 DWM 绘制原生满强度阴影，再通过 WM_NCCALCSIZE 去掉边框
    let style: u32 = 0x00CF_0000;
    let ex_style: u32 = 0x0004_0000; // WS_EX_APPWINDOW
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_w.as_ptr(),
            title_w.as_ptr(),
            style,
            init_wx,
            init_wy,
            init_ww,
            init_wh,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    // Per-Monitor V2：按窗口实际所在显示器 DPI 计算缩放与初始尺寸/居中位置
    let scale = winapi::dpi_scale_for_window(hwnd);
    let (ww, wh) = ui::window_size(scale);
    let wx = area.left + ((area.right - area.left - ww) / 2).max(0);
    let wy = area.top + ((area.bottom - area.top - wh) / 2).max(0);
    if wx != init_wx || wy != init_wy || ww != init_ww || wh != init_wh {
        unsafe {
            SetWindowPos(hwnd, null_mut(), wx, wy, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    let tip_hwnd = popup::create_tooltip(hinstance);
    let menu_hwnd = popup::create_menu(hinstance, hwnd);

    let engine = Engine::new();
    engine.set_params(Params::from_config(&cfg));
    let taskbar_created_name = winapi::wide("TaskbarCreated");
    let msg_taskbar_created = unsafe { RegisterWindowMessageW(taskbar_created_name.as_ptr()) };
    let whitelist_keys: Vec<String> = cfg
        .whitelist
        .iter()
        .map(|p| config::normalize_path_key(p))
        .collect();

    let mut app = Box::new(App {
        hwnd,
        hinst: hinstance,
        engine,
        hook: None,
        cfg,
        admin,
        pal,
        page: Page::Main,
        settings_scroll: 0,
        whitelist_visuals: Vec::new(),
        whitelist_keys,
        running_procs: Vec::new(),
        running_scroll: 0,
        running_refresh_at: None,
        transition_from: None,
        transition_started: None,
        sound: SoundBank::new(),
        scale,
        bb: None,
        visible: true,
        hover: None,
        hover_hint: false,
        last_mouse: None,
        pressed_btn: None,
        pressed_slider: None,
        scroll_drag: None,
        dragging: false,
        drag_off: (0, 0),
        capture: None,
        hint: DEFAULT_HINT.to_string(),
        hint_tone: Tone::Muted,
        hint_deadline: None,
        last_engine_error: String::new(),
        tray_ok: false,
        last_tray_running: None,
        msg_taskbar_created,
        close_notified: false,
        exiting: false,
        dirty: false,
        save_deadline: None,
        tip_hwnd,
        menu_hwnd,
        tip_candidate: None,
        tip_show_at: None,
        timer_interval: 0, // 0 表示尚未创建，首次 update_timer_interval 会按当前状态创建定时器
        started: Instant::now(),
        trimmed: false,
        idle_since: None,
        idle_trimmed: false,
        cleaned: false,
    });

    // 安装全局钩子
    // 仅冒烟测试构建（feature = smoke-injected）才允许 KEYPULSE_TEST_INJECTED 放开注入事件过滤；
    // 正式构建 allow_injected 固定为 false，不带测试后门。
    #[cfg(feature = "smoke-injected")]
    let allow_injected = std::env::var_os("KEYPULSE_TEST_INJECTED").is_some();
    #[cfg(not(feature = "smoke-injected"))]
    let allow_injected = false;
    match InputHook::start(hwnd, app.cfg.hotkey, app.cfg.stop_key, allow_injected) {
        Ok(h) => {
            h.set_whitelist(app.cfg.whitelist_enabled, &app.cfg.whitelist);
            app.hook = Some(h);
        }
        Err(e) => {
            // 保留 WinError 等详细原因，直接展示在底栏
            app.hint = format!("全局钩子不可用：{e}");
            app.hint_tone = Tone::Danger;
            app.hint_deadline = None;
        }
    }

    // DWM：去掉 1px 边框线 + 8px 圆角（阴影保持 Windows 原生强度）
    winapi::dwm_strip_border(hwnd);

    // 托盘图标
    app.setup_tray();

    // 把 App 挂到全局，之后消息进入 on_message
    let raw = Box::into_raw(app);
    APP_PTR.store(raw, Ordering::Release);
    let app = unsafe { &mut *raw };

    unsafe {
        // 首帧刷新，随后显示窗口
        ShowWindow(hwnd, if show_cmd == 0 { SW_SHOWNORMAL } else { show_cmd });
        UpdateWindow(hwnd);
        // 关键：窗口创建时系统已按默认带框样式缓存了非客户区，这里用 SWP_FRAMECHANGED 重新走一遍
        // WM_NCCALCSIZE，让「客户区 = 整个窗口」的自定义处理真正生效，同时保留 DWM 原生阴影。
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        SetForegroundWindow(hwnd);
    }
    app.update_timer_interval();
    app.repaint();

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let ptr = APP_PTR.swap(null_mut(), Ordering::AcqRel);
        if !ptr.is_null() {
            drop(Box::from_raw(ptr));
        }
    }
}

