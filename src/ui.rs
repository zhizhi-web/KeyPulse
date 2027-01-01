//! 主界面与内嵌设置页的布局、命中测试与整窗绘制（逻辑坐标 412×718，按 DPI 缩放）。

use crate::config::Config;
use crate::engine::{hold_upper_bound, STATE_DELAYING, STATE_IDLE, STATE_RUNNING};
use crate::gfx::{measure_text_logical, Align, Backbuffer, Canvas, WEIGHT_BOLD, WEIGHT_REGULAR, WEIGHT_SEMIBOLD};
use crate::keycodes::key_name;
use crate::theme::{scale_luma, with_alpha, Palette};
use crate::winapi::{short_file_name, AppVisual, RunningProcess};

pub const W: f32 = 412.0;
pub const H: f32 = 718.0;

pub const HERO_BOX: (f32, f32, f32, f32) = (36.0, 72.0, 72.0, 72.0);
pub const SETTINGS_BOX: (f32, f32, f32, f32) = (282.0, 14.0, 32.0, 30.0);
pub const MIN_BOX: (f32, f32, f32, f32) = (324.0, 14.0, 30.0, 30.0);
pub const CLOSE_BOX: (f32, f32, f32, f32) = (362.0, 14.0, 30.0, 30.0);
pub const TARGET_BOX: (f32, f32, f32, f32) = (211.0, 210.0, 164.0, 40.0);
pub const HOTKEY_BOX: (f32, f32, f32, f32) = (211.0, 566.0, 164.0, 40.0);
pub const STOP_BOX: (f32, f32, f32, f32) = (211.0, 616.0, 164.0, 40.0);
pub const SLIDER_CENTERS_Y: [f32; 4] = [343.5, 392.5, 441.5, 490.5];
pub const SLIDER_X: f32 = 37.0;
pub const SLIDER_W: f32 = 338.0;
// 主界面、设置页、运行中页所有卡片统一圆角
const CARD_RADIUS: f32 = 16.0;

// 设置页控件（内容区顶部与主页 y=56 对齐，底部与主页卡片 y=672 对齐）
pub const SOUND_TOGGLE_BOX: (f32, f32, f32, f32) = (316.0, 84.0, 54.0, 30.0);
pub const STORY_TOGGLE_BOX: (f32, f32, f32, f32) = (316.0, 163.0, 54.0, 30.0);
pub const WHITELIST_TOGGLE_BOX: (f32, f32, f32, f32) = (316.0, 252.0, 54.0, 30.0);
pub const ADD_FILE_BOX: (f32, f32, f32, f32) = (211.0, 302.0, 76.0, 28.0);
pub const ADD_RUNNING_BOX: (f32, f32, f32, f32) = (293.0, 302.0, 82.0, 28.0);
pub const LIST_X: f32 = 37.0;
pub const LIST_Y: f32 = 339.0;
pub const LIST_W: f32 = 338.0;
pub const ROW_H: f32 = 48.0;
pub const ROW_GAP: f32 = 6.0;
pub const VISIBLE_ROWS: usize = 6;

// 白名单列表与运行中程序列表共用的行布局（直接展示系统图标，不加底托）
const ROW_ICON_X: f32 = 10.0;
const ROW_ICON_Y: f32 = 10.0;
const ROW_ICON_SIZE: f32 = 28.0;
const ROW_TEXT_X: f32 = 48.0;
const ROW_TEXT_W: f32 = 210.0;
const ROW_PILL_W: f32 = 62.0;
const ROW_PILL_H: f32 = 22.0;
const ROW_PILL_Y: f32 = 13.0;

// 运行中程序选择页
pub const RUNNING_LIST_Y: f32 = 174.0;
pub const RUNNING_VISIBLE_ROWS: usize = 9;

#[derive(Clone, Copy)]
struct ListLayout {
    y: f32,
    visible_rows: usize,
}

const WHITELIST_LIST: ListLayout = ListLayout {
    y: LIST_Y,
    visible_rows: VISIBLE_ROWS,
};
const RUNNING_LIST: ListLayout = ListLayout {
    y: RUNNING_LIST_Y,
    visible_rows: RUNNING_VISIBLE_ROWS,
};

impl ListLayout {
    fn row_rect(&self, row: usize) -> (f32, f32, f32, f32) {
        (LIST_X, self.y + row as f32 * (ROW_H + ROW_GAP), LIST_W, ROW_H)
    }

    fn pill_rect(&self, row: usize) -> (f32, f32, f32, f32) {
        let (x, y, w, _) = self.row_rect(row);
        (x + w - 10.0 - ROW_PILL_W, y + ROW_PILL_Y, ROW_PILL_W, ROW_PILL_H)
    }

    fn max_scroll(&self, len: usize) -> usize {
        len.saturating_sub(self.visible_rows)
    }

    /// 返回 (实际滚动索引, 当前可见行数)。
    fn visible(&self, len: usize, scroll: usize) -> (usize, usize) {
        let scroll = scroll.min(self.max_scroll(len));
        let visible = len.saturating_sub(scroll).min(self.visible_rows);
        (scroll, visible)
    }
}

// 列表右侧滚动条（白名单页与运行中程序页共用）
pub const SCROLLBAR_X: f32 = LIST_X + LIST_W + 5.0;
pub const SCROLLBAR_W: f32 = 4.0;
const SCROLLBAR_HIT_LEFT: f32 = LIST_X + LIST_W + 3.0;
const SCROLLBAR_HIT_RIGHT: f32 = SCROLLBAR_X + SCROLLBAR_W + 6.0;

/// 底栏文字行：上方卡片底边 y=672、窗口底边 y=717，文字行中心取 694.5，
/// 使字形在剩余底栏空间内上下留白一致（约 17px / 17px）。
pub const FOOTER_Y: f32 = 684.0;
pub const FOOTER_H: f32 = 21.0;
pub const HINT_BOX: (f32, f32, f32, f32) = (22.0, FOOTER_Y, 240.0, FOOTER_H);
pub const LINK_TEXT: &str = "未提权 · 以管理员重启";
pub const ADMIN_TEXT: &str = "已以管理员身份运行";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Muted,
    Accent,
    Warn,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Main,
    Settings,
    Running,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hover {
    Hero,
    Settings,
    Min,
    Close,
    Target,
    Hotkey,
    Stop,
    Slider(usize),
    Link,
    SoundToggle,
    StoryToggle,
    WhitelistToggle,
    AddFile,
    AddRunning,
    RemoveProgram(usize),
    RunningRow(usize),
    Scrollbar,
}

pub struct UiState<'a> {
    pub pal: &'static Palette,
    pub scale: f32,
    pub cfg: &'a Config,
    pub page: Page,
    pub state: u8,
    pub count: u64,
    pub remaining_delay: f32,
    pub hint: &'a str,
    pub hint_tone: Tone,
    pub admin: bool,
    pub capture_slot: Option<u8>, // 0=target, 1=hotkey, 2=stop
    pub capture_remaining: f32,
    pub hover: Option<Hover>,
    pub pressed: Option<Hover>,
    pub whitelist_scroll: usize,
    pub whitelist_visuals: &'a [AppVisual],
    pub whitelist_keys: &'a [String],
    pub running: &'a [RunningProcess],
    pub running_scroll: usize,
}

pub fn link_rect(scale: f32) -> (f32, f32, f32, f32) {
    let tw = measure_text_logical(scale, LINK_TEXT, 11.5, WEIGHT_SEMIBOLD);
    let w = tw + 2.0;
    (390.0 - w, FOOTER_Y, w, FOOTER_H)
}

/// 底部提示文字可用宽度（管理员时占满一行；否则给右侧「以管理员重启」链接让位）。
pub fn hint_text_width(scale: f32, admin: bool) -> f32 {
    if admin {
        // 管理员底栏右侧固定绘制「已以管理员身份运行」，提前扣除其宽度，长提示截断时不会与其重叠
        let admin_w = measure_text_logical(scale, ADMIN_TEXT, 11.5, WEIGHT_REGULAR);
        (390.0 - admin_w - 8.0 - HINT_BOX.0).max(60.0)
    } else {
        let lr = link_rect(scale);
        (lr.0 - 30.0 - HINT_BOX.0).max(60.0)
    }
}

pub fn whitelist_row_rect(row: usize) -> (f32, f32, f32, f32) {
    WHITELIST_LIST.row_rect(row)
}

pub fn whitelist_remove_rect(row: usize) -> (f32, f32, f32, f32) {
    WHITELIST_LIST.pill_rect(row)
}

pub fn max_whitelist_scroll(len: usize) -> usize {
    WHITELIST_LIST.max_scroll(len)
}

pub fn running_row_rect(row: usize) -> (f32, f32, f32, f32) {
    RUNNING_LIST.row_rect(row)
}

pub fn max_running_scroll(len: usize) -> usize {
    RUNNING_LIST.max_scroll(len)
}

#[derive(Clone, Copy, Debug)]
pub struct ScrollMetrics {
    pub track_y: f32,
    pub track_h: f32,
    pub thumb_y: f32,
    pub thumb_h: f32,
    pub travel: f32,
    pub max_scroll: usize,
}

pub fn scroll_metrics(len: usize, visible_rows: usize, scroll: usize, track_y: f32) -> Option<ScrollMetrics> {
    let max_scroll = len.saturating_sub(visible_rows);
    if max_scroll == 0 || visible_rows == 0 {
        return None;
    }
    let track_h = visible_rows as f32 * ROW_H + (visible_rows - 1) as f32 * ROW_GAP;
    let frac = visible_rows as f32 / len as f32;
    let thumb_h = (track_h * frac).max(26.0);
    let travel = (track_h - thumb_h).max(0.0);
    let pos = scroll.min(max_scroll) as f32 / max_scroll as f32;
    Some(ScrollMetrics {
        track_y,
        track_h,
        thumb_y: track_y + travel * pos,
        thumb_h,
        travel,
        max_scroll,
    })
}

fn scrollbar_hit(
    x: f32,
    y: f32,
    len: usize,
    visible_rows: usize,
    scroll: usize,
    track_y: f32,
) -> bool {
    if x < SCROLLBAR_HIT_LEFT || x > SCROLLBAR_HIT_RIGHT {
        return false;
    }
    match scroll_metrics(len, visible_rows, scroll, track_y) {
        Some(m) => y >= m.track_y && y <= m.track_y + m.track_h,
        None => false,
    }
}

fn in_rect(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3
}

/// 全局命中测试（逻辑坐标）。hint 标签单独由 App 判定是否悬停显示全文。
pub fn hit_test(
    x: f32,
    y: f32,
    scale: f32,
    admin: bool,
    page: Page,
    whitelist_len: usize,
    whitelist_scroll: usize,
    running_len: usize,
    running_scroll: usize,
) -> Option<Hover> {
    if in_rect(x, y, CLOSE_BOX) {
        return Some(Hover::Close);
    }
    if in_rect(x, y, MIN_BOX) {
        return Some(Hover::Min);
    }
    if in_rect(x, y, SETTINGS_BOX) {
        return Some(Hover::Settings);
    }
    match page {
        Page::Main => {
            if in_rect(x, y, HERO_BOX) {
                return Some(Hover::Hero);
            }
            if in_rect(x, y, TARGET_BOX) {
                return Some(Hover::Target);
            }
            if in_rect(x, y, HOTKEY_BOX) {
                return Some(Hover::Hotkey);
            }
            if in_rect(x, y, STOP_BOX) {
                return Some(Hover::Stop);
            }
            for i in 0..4 {
                let cy = SLIDER_CENTERS_Y[i];
                if x >= SLIDER_X - 10.0 && x <= SLIDER_X + SLIDER_W + 10.0 && y >= cy - 12.0 && y <= cy + 12.0 {
                    return Some(Hover::Slider(i));
                }
            }
            if !admin && in_rect(x, y, link_rect(scale)) {
                return Some(Hover::Link);
            }
        }
        Page::Settings => {
            if in_rect(x, y, SOUND_TOGGLE_BOX) {
                return Some(Hover::SoundToggle);
            }
            if in_rect(x, y, STORY_TOGGLE_BOX) {
                return Some(Hover::StoryToggle);
            }
            if in_rect(x, y, WHITELIST_TOGGLE_BOX) {
                return Some(Hover::WhitelistToggle);
            }
            if in_rect(x, y, ADD_FILE_BOX) {
                return Some(Hover::AddFile);
            }
            if in_rect(x, y, ADD_RUNNING_BOX) {
                return Some(Hover::AddRunning);
            }
            let (scroll, visible) = WHITELIST_LIST.visible(whitelist_len, whitelist_scroll);
            for row in 0..visible {
                if in_rect(x, y, whitelist_remove_rect(row)) {
                    return Some(Hover::RemoveProgram(scroll + row));
                }
            }
            if scrollbar_hit(x, y, whitelist_len, VISIBLE_ROWS, scroll, LIST_Y) {
                return Some(Hover::Scrollbar);
            }
            if !admin && in_rect(x, y, link_rect(scale)) {
                return Some(Hover::Link);
            }
        }
        Page::Running => {
            let (scroll, visible) = RUNNING_LIST.visible(running_len, running_scroll);
            for row in 0..visible {
                if in_rect(x, y, running_row_rect(row)) {
                    return Some(Hover::RunningRow(scroll + row));
                }
            }
            if scrollbar_hit(x, y, running_len, RUNNING_VISIBLE_ROWS, scroll, RUNNING_LIST_Y) {
                return Some(Hover::Scrollbar);
            }
            if !admin && in_rect(x, y, link_rect(scale)) {
                return Some(Hover::Link);
            }
        }
    }
    None
}

// ---------- 文字辅助 ----------

fn fmt_delay_label(v: f64) -> String {
    if v <= 0.0 {
        "关闭".to_string()
    } else {
        format!("{v:.1} 秒")
    }
}

fn fmt_jitter(v: i32) -> String {
    if v <= 0 {
        "关闭".to_string()
    } else {
        format!("±{v}%")
    }
}

fn hero_texts(st: &UiState<'_>) -> (String, String, String) {
    let cfg = st.cfg;
    let tn = key_name(cfg.target);
    let th = key_name(cfg.hotkey);
    let ts = key_name(cfg.stop_key);
    let state_text = match st.state {
        STATE_RUNNING => format!("运行中 · {} 次/秒", cfg.cps),
        STATE_DELAYING => format!("准备中 · {:.1} 秒后开始", st.remaining_delay.max(0.0)),
        _ => "待机中".to_string(),
    };
    let active = st.state != STATE_IDLE;
    let (sub, count_text) = if active || st.count > 0 {
        let mut sub = format!("{tn} · 按下 {} ms", cfg.hold_ms);
        if cfg.jitter_pct > 0 {
            sub.push_str(&format!(" · 抖动 ±{}%", cfg.jitter_pct));
        }
        (sub, format!("本次已连点 {} 次", st.count))
    } else {
        let sub = format!("按 {th} 开始 / 暂停 · 急停 {ts}");
        let mut count = format!("{tn} · {} 次/秒", cfg.cps);
        if cfg.jitter_pct > 0 {
            count.push_str(&format!(" · 抖动 ±{}%", cfg.jitter_pct));
        }
        (sub, count)
    };
    (state_text, sub, count_text)
}

// ---------- 整窗绘制 ----------

pub fn draw_main(bb: &Backbuffer, st: &UiState<'_>) {
    let c = Canvas::new(bb, st.scale);
    let pal = st.pal;
    let s = st.scale;
    let hv = st.hover;
    let pr = st.pressed;

    // 背景 + 外描边（圆角 8，DWM 负责裁剪与原生阴影）
    c.fill_round(0.0, 0.0, W, H, 8.0, pal.bg);
    c.stroke_round(0.0, 0.0, W, H, 8.0, 1.0, pal.border);

    draw_titlebar_shapes(&c, st, pal, hv, pr);
    match st.page {
        Page::Main => {
            draw_hero(&c, st, pal);
            draw_target_card(&c, st, pal, hv);
            draw_rhythm_card(&c, st, pal, hv, pr);
            draw_hotkey_card(&c, st, pal, hv);
        }
        Page::Settings => draw_settings_shapes(&c, st, pal, hv, pr),
        Page::Running => draw_running_shapes(&c, st, pal, hv, pr),
    }
    // 高清图标走 GDI+（位图 + 双三次插值），须在 flush 前绘制
    draw_list_icons(&c, st, true);

    // 所有 GDI+ 内容完成后再统一画文字层（形状各自在内部已 flush）
    c.flush_shapes();
    draw_titlebar_texts(&c, pal);
    match st.page {
        Page::Main => draw_main_texts(&c, st, pal),
        Page::Settings => draw_settings_texts(&c, st, pal, hv, pr),
        Page::Running => draw_running_texts(&c, st, pal),
    }
    draw_footer_texts(&c, st, pal, s, hv);
    // 文字层里还包含少量 GDI+ 线条（链接下划线），最后再提交一次
    c.flush_shapes();
    // 仅个别位图创建失败的图标退回 GDI DrawIconEx
    draw_list_icons(&c, st, false);
}

fn draw_titlebar_shapes(c: &Canvas, st: &UiState<'_>, pal: &Palette, hv: Option<Hover>, pr: Option<Hover>) {
    // Logo 22×22 @(20,18)
    c.fill_round_gradient_diag(20.0, 18.0, 22.0, 22.0, 4.8, 0xFF6E7DFF, 0xFFA26BFF);
    let (cx, cy) = (31.0, 29.0);
    c.draw_circle_stroke(cx, cy, 76.0 / 256.0 * 22.0, 15.0 / 256.0 * 22.0, 0x60FF_FFFF);
    c.draw_circle_stroke(cx, cy, 46.0 / 256.0 * 22.0, 15.0 / 256.0 * 22.0, 0xACFF_FFFF);
    c.fill_circle(cx, cy, 20.0 / 256.0 * 22.0, 0xFFFF_FFFF);

    // 设置 / 返回
    let settings_hover = hv == Some(Hover::Settings);
    if settings_hover || pr == Some(Hover::Settings) {
        c.fill_round(SETTINGS_BOX.0, SETTINGS_BOX.1, SETTINGS_BOX.2, SETTINGS_BOX.3, 8.0, pal.btn_hover);
    }
    let (gx, gy) = (SETTINGS_BOX.0 + 16.0, SETTINGS_BOX.1 + 15.0);
    let icon_color = if settings_hover { pal.text } else { pal.text2 };
    if st.page == Page::Main {
        // 齿轮：8 根圆头短齿 + 外环 + 中心点
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::PI / 4.0;
            let (sin_a, cos_a) = (a.sin(), a.cos());
            c.draw_line(
                gx + sin_a * 5.0,
                gy - cos_a * 5.0,
                gx + sin_a * 7.5,
                gy - cos_a * 7.5,
                2.1,
                icon_color,
            );
        }
        c.draw_circle_stroke(gx, gy, 4.7, 1.7, icon_color);
        c.fill_circle(gx, gy, 1.4, icon_color);
    } else {
        // 返回：左箭头
        c.draw_line(gx + 4.5, gy, gx - 5.0, gy, 1.8, icon_color);
        c.draw_line(gx - 1.0, gy - 4.5, gx - 5.0, gy, 1.8, icon_color);
        c.draw_line(gx - 1.0, gy + 4.5, gx - 5.0, gy, 1.8, icon_color);
    }

    // 最小化
    let min_hover = hv == Some(Hover::Min);
    if min_hover {
        c.fill_round(MIN_BOX.0, MIN_BOX.1, MIN_BOX.2, MIN_BOX.3, 8.0, pal.btn_hover);
    }
    let (mx, my) = (MIN_BOX.0 + 15.0, MIN_BOX.1 + 15.0);
    c.draw_line(mx - 5.0, my, mx + 5.0, my, 1.5, if min_hover { pal.text } else { pal.text2 });

    // 关闭
    let close_hover = hv == Some(Hover::Close);
    if close_hover {
        c.fill_round(CLOSE_BOX.0, CLOSE_BOX.1, CLOSE_BOX.2, CLOSE_BOX.3, 8.0, 0xFFE5484D);
    }
    let close_color = if close_hover { 0xFFFF_FFFF } else { pal.text2 };
    let (kx, ky) = (CLOSE_BOX.0 + 15.0, CLOSE_BOX.1 + 15.0);
    c.draw_line(kx - 5.0, ky - 5.0, kx + 5.0, ky + 5.0, 1.6, close_color);
    c.draw_line(kx - 5.0, ky + 5.0, kx + 5.0, ky - 5.0, 1.6, close_color);
}

fn draw_titlebar_texts(c: &Canvas, pal: &Palette) {
    c.text("KeyPulse", 50.0, 18.0, 120.0, 22.0, 15.0, WEIGHT_BOLD, pal.text, Align::Left, false);
}

fn draw_hero(c: &Canvas, st: &UiState<'_>, pal: &Palette) {
    card(c, pal, 20.0, 56.0, 372.0, 104.0);
    let (mut c1, mut c2) = match st.state {
        STATE_RUNNING => (0xFF18B27A_u32, 0xFF3ED598_u32),
        STATE_DELAYING => (0xFFF59E42_u32, 0xFFFFC15E_u32),
        _ => (0xFF6C7CFF_u32, 0xFF9B7BFF_u32),
    };
    let hovered = st.hover == Some(Hover::Hero);
    let pressed = st.pressed == Some(Hover::Hero);
    let factor = if pressed { 0.892 } else if hovered { 1.12 } else { 1.0 };
    if factor != 1.0 {
        c1 = scale_luma(c1, factor);
        c2 = scale_luma(c2, factor);
    }
    let (cx, cy) = (72.0, 108.0);
    if st.state != STATE_IDLE {
        // 3px 外圈（实际是 alpha64 的填充圆，直径 67）
        c.fill_circle(cx, cy, 33.5, (c1 & 0x00FF_FFFF) | 0x4000_0000);
    }
    c.fill_circle_gradient(cx, cy, 29.0, c1, c2);
    if st.state == STATE_RUNNING {
        // 暂停：两条 8×24 圆角白条，间距 6
        c.fill_round(cx - 11.0, cy - 12.0, 8.0, 24.0, 3.0, 0xFFFF_FFFF);
        c.fill_round(cx + 3.0, cy - 12.0, 8.0, 24.0, 3.0, 0xFFFF_FFFF);
    } else {
        // 播放：右向三角，4.5px 圆角描边
        c.fill_triangle_round([(cx - 5.0, cy - 11.0), (cx + 12.0, cy), (cx - 5.0, cy + 11.0)], 0xFFFF_FFFF, 4.5);
    }
}

fn card(c: &Canvas, pal: &Palette, x: f32, y: f32, w: f32, h: f32) {
    c.fill_round(x, y, w, h, CARD_RADIUS, pal.card);
    c.stroke_round(x, y, w, h, CARD_RADIUS, 1.0, pal.border);
}

fn draw_capture_box(c: &Canvas, pal: &Palette, rect: (f32, f32, f32, f32), hovered: bool, capturing: bool) {
    let (x, y, w, h) = rect;
    let bg = if capturing { pal.capture_bg } else { pal.card_hi };
    let border = if capturing || hovered { pal.accent } else { pal.border_hi };
    c.fill_round(x, y, w, h, 11.0, bg);
    c.stroke_round(x, y, w, h, 11.0, 1.0, border);
}

fn draw_target_card(c: &Canvas, st: &UiState<'_>, pal: &Palette, hv: Option<Hover>) {
    card(c, pal, 20.0, 172.0, 372.0, 94.0);
    draw_capture_box(c, pal, TARGET_BOX, hv == Some(Hover::Target), st.capture_slot == Some(0));
}

fn slider_ratio(cfg: &Config, i: usize) -> f32 {
    let (min, max, val) = match i {
        0 => (1.0, 50.0, cfg.cps as f32),
        1 => (1.0, hold_upper_bound(cfg.cps as f32) as f32, cfg.hold_ms as f32),
        2 => (0.0, 50.0, cfg.jitter_pct as f32),
        _ => (0.0, 50.0, (cfg.delay_s * 10.0) as f32),
    };
    if max <= min {
        0.5
    } else {
        ((val - min) / (max - min)).clamp(0.0, 1.0)
    }
}

fn draw_rhythm_card(c: &Canvas, st: &UiState<'_>, pal: &Palette, hv: Option<Hover>, pr: Option<Hover>) {
    card(c, pal, 20.0, 278.0, 372.0, 238.0);
    for i in 0..4 {
        let cy = SLIDER_CENTERS_Y[i];
        let ratio = slider_ratio(st.cfg, i);
        let cx = SLIDER_X + 10.0 + ratio * (SLIDER_W - 20.0);
        // 轨道
        c.fill_round(SLIDER_X, cy - 3.0, SLIDER_W, 6.0, 3.0, pal.track);
        if ratio > 0.0 {
            let w = (cx - SLIDER_X).max(6.0);
            c.fill_round_gradient_h(SLIDER_X, cy - 3.0, w, 6.0, 3.0, pal.accent, pal.accent_hi);
        }
        // 手柄：外环渐变 + 白芯
        let active = hv == Some(Hover::Slider(i)) || pr == Some(Hover::Slider(i));
        let f = if pr == Some(Hover::Slider(i)) {
            0.92
        } else if active {
            1.1
        } else {
            1.0
        };
        c.fill_circle_gradient(cx, cy, 10.0, scale_luma(pal.accent, f), scale_luma(pal.accent_hi, f));
        c.fill_circle(cx, cy, 7.6, 0xFFFF_FFFF);
    }
}

fn draw_hotkey_card(c: &Canvas, st: &UiState<'_>, pal: &Palette, hv: Option<Hover>) {
    card(c, pal, 20.0, 528.0, 372.0, 144.0);
    draw_capture_box(c, pal, HOTKEY_BOX, hv == Some(Hover::Hotkey), st.capture_slot == Some(1));
    draw_capture_box(c, pal, STOP_BOX, hv == Some(Hover::Stop), st.capture_slot == Some(2));
}

// ---------- 设置页绘制 ----------

fn draw_toggle(c: &Canvas, pal: &Palette, rect: (f32, f32, f32, f32), on: bool, hovered: bool, pressed: bool) {
    let x = rect.0 + 5.0;
    let y = rect.1 + 3.0;
    let w = 44.0;
    let h = 24.0;
    let f = if pressed { 0.9 } else if hovered { 1.08 } else { 1.0 };
    if on {
        c.fill_round_gradient_h(
            x,
            y,
            w,
            h,
            12.0,
            scale_luma(pal.accent, f),
            scale_luma(pal.accent_hi, f),
        );
    } else {
        let track = if hovered { pal.border_hi } else { pal.track };
        c.fill_round(x, y, w, h, 12.0, track);
        c.stroke_round(x, y, w, h, 12.0, 1.0, if hovered { pal.border_hi } else { pal.border });
    }
    let cx = if on { x + w - 12.0 } else { x + 12.0 };
    c.fill_circle(cx, y + h / 2.0, 9.0, 0xFFFF_FFFF);
}

fn draw_soft_button(c: &Canvas, pal: &Palette, rect: (f32, f32, f32, f32), hovered: bool, pressed: bool) {
    let (x, y, w, h) = rect;
    let fill = if pressed {
        scale_luma(pal.accent_soft, 0.92)
    } else if hovered {
        with_alpha(pal.accent, 0x33)
    } else {
        pal.accent_soft
    };
    c.fill_round(x, y, w, h, 8.0, fill);
    c.stroke_round(x, y, w, h, 8.0, 1.0, if hovered { pal.accent } else { with_alpha(pal.accent, 0x66) });
}

fn draw_scrollbar(
    c: &Canvas,
    pal: &Palette,
    len: usize,
    visible_rows: usize,
    scroll: usize,
    track_y: f32,
    active: bool,
) {
    let Some(m) = scroll_metrics(len, visible_rows, scroll, track_y) else {
        return;
    };
    let track_color = if active {
        with_alpha(pal.accent, 0x33)
    } else {
        pal.track
    };
    c.fill_round(SCROLLBAR_X, m.track_y, SCROLLBAR_W, m.track_h, 2.0, track_color);
    // 悬停 / 拖动时滑块略微加宽并切换为强调色，方便抓取
    let thumb_w = if active { SCROLLBAR_W + 3.0 } else { SCROLLBAR_W };
    let thumb_x = SCROLLBAR_X - (thumb_w - SCROLLBAR_W) / 2.0;
    c.fill_round(
        thumb_x,
        m.thumb_y,
        thumb_w,
        m.thumb_h,
        thumb_w / 2.0,
        if active { pal.accent } else { pal.border_hi },
    );
}

/// 两类列表共用的行底板与右侧胶囊底板。
fn draw_list_row_shapes(
    c: &Canvas,
    pal: &Palette,
    layout: ListLayout,
    row: usize,
    row_hovered: bool,
    row_pressed: bool,
    pill_fill: u32,
    pill_border: Option<u32>,
) {
    let (rx, ry, rw, rh) = layout.row_rect(row);
    let fill = if row_pressed {
        with_alpha(pal.accent, 0x26)
    } else if row_hovered {
        with_alpha(pal.accent, 0x12)
    } else {
        pal.card_hi
    };
    c.fill_round(rx, ry, rw, rh, 10.0, fill);
    c.stroke_round(
        rx,
        ry,
        rw,
        rh,
        10.0,
        1.0,
        if row_hovered || row_pressed { pal.accent } else { pal.border },
    );
    let (px, py, pw, ph) = layout.pill_rect(row);
    c.fill_round(px, py, pw, ph, ph / 2.0, pill_fill);
    if let Some(border) = pill_border {
        c.stroke_round(px, py, pw, ph, ph / 2.0, 1.0, border);
    }
}

/// 两类列表共用的行文字：应用名 + 完整路径 + 右侧胶囊文字。
#[allow(clippy::too_many_arguments)]
fn draw_list_row_texts(
    c: &Canvas,
    pal: &Palette,
    layout: ListLayout,
    row: usize,
    name: &str,
    path: &str,
    pill_label: &str,
    pill_color: u32,
) {
    let (rx, ry, _, _) = layout.row_rect(row);
    c.text(
        name,
        rx + ROW_TEXT_X,
        ry + 6.0,
        ROW_TEXT_W,
        18.0,
        12.5,
        WEIGHT_SEMIBOLD,
        pal.text,
        Align::Left,
        true,
    );
    c.text(
        path,
        rx + ROW_TEXT_X,
        ry + 25.0,
        ROW_TEXT_W,
        15.0,
        10.5,
        WEIGHT_REGULAR,
        pal.muted,
        Align::Left,
        true,
    );
    let (px, py, pw, ph) = layout.pill_rect(row);
    c.text(
        pill_label,
        px,
        py,
        pw,
        ph,
        11.0,
        WEIGHT_SEMIBOLD,
        pill_color,
        Align::Center,
        false,
    );
}

fn draw_list_icon(c: &Canvas, visual: &AppVisual, x: f32, y: f32, gdiplus: bool) {
    if gdiplus {
        if !visual.bitmap.is_null() {
            c.draw_icon_bitmap(visual.bitmap, x, y, ROW_ICON_SIZE);
        }
    } else if !visual.icon.is_null() {
        c.draw_icon(visual.icon, x, y, ROW_ICON_SIZE);
    }
}

/// 统一绘制白名单列表与运行中程序列表的左侧系统图标（不加底托）。
/// `gdiplus = true` 走 GDI+ 高质量位图（flush 前）；`false` 仅绘制极少数 HICON 兜底（flush 后）。
fn draw_list_icons(c: &Canvas, st: &UiState<'_>, gdiplus: bool) {
    match st.page {
        Page::Settings => {
            let len = st.cfg.whitelist.len();
            let (scroll, visible) = WHITELIST_LIST.visible(len, st.whitelist_scroll);
            for row in 0..visible {
                if let Some(visual) = st.whitelist_visuals.get(scroll + row) {
                    let (rx, ry, _, _) = WHITELIST_LIST.row_rect(row);
                    draw_list_icon(c, visual, rx + ROW_ICON_X, ry + ROW_ICON_Y, gdiplus);
                }
            }
        }
        Page::Running => {
            let len = st.running.len();
            let (scroll, visible) = RUNNING_LIST.visible(len, st.running_scroll);
            for row in 0..visible {
                if let Some(proc) = st.running.get(scroll + row) {
                    let (rx, ry, _, _) = RUNNING_LIST.row_rect(row);
                    draw_list_icon(c, &proc.visual, rx + ROW_ICON_X, ry + ROW_ICON_Y, gdiplus);
                }
            }
        }
        Page::Main => {}
    }
}

fn draw_settings_shapes(c: &Canvas, st: &UiState<'_>, pal: &Palette, hv: Option<Hover>, pr: Option<Hover>) {
    // 顶部卡片：音效 + 剧情模式
    card(c, pal, 20.0, 56.0, 372.0, 156.0);
    draw_toggle(
        c,
        pal,
        SOUND_TOGGLE_BOX,
        st.cfg.sound_enabled,
        hv == Some(Hover::SoundToggle),
        pr == Some(Hover::SoundToggle),
    );
    c.draw_line(37.0, 137.0, 375.0, 137.0, 1.0, pal.border);
    draw_toggle(
        c,
        pal,
        STORY_TOGGLE_BOX,
        st.cfg.story_mode,
        hv == Some(Hover::StoryToggle),
        pr == Some(Hover::StoryToggle),
    );

    // 白名单卡片（底部与主页最后一张卡片 y=672 对齐）
    card(c, pal, 20.0, 224.0, 372.0, 448.0);
    draw_toggle(
        c,
        pal,
        WHITELIST_TOGGLE_BOX,
        st.cfg.whitelist_enabled,
        hv == Some(Hover::WhitelistToggle),
        pr == Some(Hover::WhitelistToggle),
    );
    c.draw_line(37.0, 297.0, 375.0, 297.0, 1.0, pal.border);

    // 添加程序按钮：选择自定义 exe / 从运行中的程序选择
    draw_soft_button(
        c,
        pal,
        ADD_FILE_BOX,
        hv == Some(Hover::AddFile),
        pr == Some(Hover::AddFile),
    );
    draw_soft_button(
        c,
        pal,
        ADD_RUNNING_BOX,
        hv == Some(Hover::AddRunning),
        pr == Some(Hover::AddRunning),
    );

    // 白名单列表（与运行中程序列表共用行布局与底板绘制）
    let len = st.cfg.whitelist.len();
    let (scroll, visible) = WHITELIST_LIST.visible(len, st.whitelist_scroll);
    for row in 0..visible {
        let idx = scroll + row;
        let remove_hover = hv == Some(Hover::RemoveProgram(idx));
        let remove_pressed = pr == Some(Hover::RemoveProgram(idx));
        let fill = if remove_pressed {
            with_alpha(pal.danger, 0x2E)
        } else if remove_hover {
            with_alpha(pal.danger, 0x1F)
        } else {
            pal.track
        };
        draw_list_row_shapes(
            c,
            pal,
            WHITELIST_LIST,
            row,
            false,
            false,
            fill,
            if remove_hover || remove_pressed {
                Some(pal.danger)
            } else {
                None
            },
        );
    }

    draw_scrollbar(
        c,
        pal,
        len,
        VISIBLE_ROWS,
        scroll,
        LIST_Y,
        hv == Some(Hover::Scrollbar) || pr == Some(Hover::Scrollbar),
    );
}

fn draw_settings_texts(
    c: &Canvas,
    st: &UiState<'_>,
    pal: &Palette,
    hv: Option<Hover>,
    pr: Option<Hover>,
) {
    // 音效
    c.text("音效", 37.0, 67.0, 200.0, 16.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    c.text("提示音", 37.0, 86.0, 210.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    c.text(
        "开始 / 停止时播放轻快短音",
        37.0,
        108.0,
        255.0,
        17.0,
        11.5,
        WEIGHT_REGULAR,
        pal.muted,
        Align::Left,
        true,
    );

    // 剧情模式
    c.text("剧情模式", 37.0, 146.0, 200.0, 16.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    c.text("仅在显示光标时连点", 37.0, 165.0, 255.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    c.text(
        "对话结束光标隐藏时自动停止",
        37.0,
        187.0,
        255.0,
        17.0,
        11.5,
        WEIGHT_REGULAR,
        pal.muted,
        Align::Left,
        true,
    );

    // 白名单模式
    c.text("白名单模式", 37.0, 235.0, 200.0, 16.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    c.text("仅白名单程序生效", 37.0, 254.0, 220.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    let empty_warn = st.cfg.whitelist_enabled && st.cfg.whitelist.is_empty();
    let sub = if empty_warn {
        "白名单为空，全局快捷键暂不会生效"
    } else {
        "开启后，仅对下列程序位于前台时响应快捷键"
    };
    c.text(
        sub,
        37.0,
        275.0,
        262.0,
        17.0,
        11.5,
        WEIGHT_REGULAR,
        if empty_warn { pal.warn } else { pal.muted },
        Align::Left,
        true,
    );

    // 列表标题、数量与两个添加按钮
    let (fx, fy, fw, fh) = ADD_FILE_BOX;
    // 标题、数量与右侧按钮共用同一行矩形，保证上下居中一致
    c.text("白名单程序", 37.0, fy, 80.0, fh, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    let count_text = format!("{} 个", st.cfg.whitelist.len());
    c.text(&count_text, 104.0, fy, 80.0, fh, 11.5, WEIGHT_REGULAR, pal.muted, Align::Left, false);
    let file_hover = hv == Some(Hover::AddFile) || pr == Some(Hover::AddFile);
    c.text(
        "选择 .exe",
        fx,
        fy,
        fw,
        fh,
        11.5,
        WEIGHT_SEMIBOLD,
        if file_hover { scale_luma(pal.accent, 0.9) } else { pal.accent },
        Align::Center,
        false,
    );
    let (rx, ry, rw, rh) = ADD_RUNNING_BOX;
    let running_hover = hv == Some(Hover::AddRunning) || pr == Some(Hover::AddRunning);
    c.text(
        "运行中程序",
        rx,
        ry,
        rw,
        rh,
        11.5,
        WEIGHT_SEMIBOLD,
        if running_hover { scale_luma(pal.accent, 0.9) } else { pal.accent },
        Align::Center,
        false,
    );

    // 空状态或列表行
    let len = st.cfg.whitelist.len();
    if len == 0 {
        let area_h = VISIBLE_ROWS as f32 * ROW_H + (VISIBLE_ROWS - 1) as f32 * ROW_GAP;
        let top = LIST_Y + (area_h - 44.0) / 2.0;
        c.text(
            "尚未添加白名单程序",
            LIST_X,
            top,
            LIST_W,
            20.0,
            12.5,
            WEIGHT_REGULAR,
            pal.muted,
            Align::Center,
            false,
        );
        c.text(
            "可选择本地 .exe 或从运行中的程序选择",
            LIST_X,
            top + 24.0,
            LIST_W,
            18.0,
            11.5,
            WEIGHT_REGULAR,
            pal.muted,
            Align::Center,
            true,
        );
    } else {
        let (scroll, visible) = WHITELIST_LIST.visible(len, st.whitelist_scroll);
        for row in 0..visible {
            let idx = scroll + row;
            let path = &st.cfg.whitelist[idx];
            let name = st
                .whitelist_visuals
                .get(idx)
                .map(|v| v.name.as_str())
                .unwrap_or_else(|| short_file_name(path));
            let remove_hover = hv == Some(Hover::RemoveProgram(idx))
                || pr == Some(Hover::RemoveProgram(idx));
            draw_list_row_texts(
                c,
                pal,
                WHITELIST_LIST,
                row,
                name,
                path,
                "移除",
                if remove_hover { pal.danger } else { pal.text2 },
            );
        }
    }
}

// ---------- 运行中程序选择页 ----------

fn draw_running_shapes(c: &Canvas, st: &UiState<'_>, pal: &Palette, hv: Option<Hover>, pr: Option<Hover>) {
    card(c, pal, 20.0, 56.0, 372.0, 616.0);
    c.draw_line(37.0, 138.0, 375.0, 138.0, 1.0, pal.border);

    let len = st.running.len();
    let (scroll, visible) = RUNNING_LIST.visible(len, st.running_scroll);
    for row in 0..visible {
        let idx = scroll + row;
        let proc = &st.running[idx];
        let hovered = hv == Some(Hover::RunningRow(idx));
        let pressed = pr == Some(Hover::RunningRow(idx));
        let added = st.whitelist_keys.iter().any(|k| k == &proc.key);
        let tag_fill = if added {
            pal.accent_soft
        } else if proc.has_window {
            with_alpha(pal.success, 0x24)
        } else {
            pal.track
        };
        draw_list_row_shapes(c, pal, RUNNING_LIST, row, hovered, pressed, tag_fill, None);
    }
    draw_scrollbar(
        c,
        pal,
        len,
        RUNNING_VISIBLE_ROWS,
        scroll,
        RUNNING_LIST_Y,
        hv == Some(Hover::Scrollbar) || pr == Some(Hover::Scrollbar),
    );
}

fn draw_running_texts(c: &Canvas, st: &UiState<'_>, pal: &Palette) {
    c.text("运行中的程序", 37.0, 68.0, 220.0, 16.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    c.text("选择一个程序加入白名单", 37.0, 88.0, 300.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    c.text(
        "含前台与后台进程 · 每秒自动刷新",
        37.0,
        109.0,
        300.0,
        17.0,
        11.5,
        WEIGHT_REGULAR,
        pal.muted,
        Align::Left,
        true,
    );

    let len = st.running.len();
    c.text(
        &format!("共 {len} 个程序"),
        37.0,
        148.0,
        160.0,
        16.0,
        11.5,
        WEIGHT_REGULAR,
        pal.muted,
        Align::Left,
        false,
    );
    c.text(
        "点击一行加入白名单",
        190.0,
        148.0,
        185.0,
        16.0,
        11.5,
        WEIGHT_REGULAR,
        pal.muted,
        Align::Right,
        false,
    );

    if len == 0 {
        let area_h = RUNNING_VISIBLE_ROWS as f32 * ROW_H + (RUNNING_VISIBLE_ROWS - 1) as f32 * ROW_GAP;
        let top = RUNNING_LIST_Y + (area_h - 24.0) / 2.0;
        c.text(
            "未读取到运行中的程序",
            LIST_X,
            top,
            LIST_W,
            24.0,
            12.5,
            WEIGHT_REGULAR,
            pal.muted,
            Align::Center,
            false,
        );
        return;
    }

    let (scroll, visible) = RUNNING_LIST.visible(len, st.running_scroll);
    for row in 0..visible {
        let idx = scroll + row;
        let proc = &st.running[idx];
        let added = st.whitelist_keys.iter().any(|k| k == &proc.key);
        let (label, color) = if added {
            ("已添加", pal.accent)
        } else if proc.has_window {
            ("前台", pal.success)
        } else {
            ("后台", pal.muted)
        };
        draw_list_row_texts(
            c,
            pal,
            RUNNING_LIST,
            row,
            &proc.visual.name,
            &proc.path,
            label,
            color,
        );
    }
}

fn tone_color(pal: &Palette, tone: Tone) -> u32 {
    match tone {
        Tone::Muted => pal.muted,
        Tone::Accent => pal.accent,
        Tone::Warn => pal.warn,
        Tone::Danger => pal.danger,
    }
}

fn draw_footer_texts(c: &Canvas, st: &UiState<'_>, pal: &Palette, s: f32, hv: Option<Hover>) {
    let hint_color = tone_color(pal, st.hint_tone);
    let hint_w = hint_text_width(s, st.admin);
    c.text(st.hint, HINT_BOX.0, HINT_BOX.1, hint_w, HINT_BOX.3, 11.5, WEIGHT_REGULAR, hint_color, Align::Left, true);
    if st.admin {
        c.text(ADMIN_TEXT, 150.0, HINT_BOX.1, 240.0, HINT_BOX.3, 11.5, WEIGHT_REGULAR, pal.muted, Align::Right, false);
    } else {
        let lr = link_rect(s);
        let color = if hv == Some(Hover::Link) { scale_luma(pal.warn, 1.15) } else { pal.warn };
        c.text(LINK_TEXT, lr.0, lr.1, lr.2, lr.3, 11.5, WEIGHT_SEMIBOLD, color, Align::Right, false);
        if hv == Some(Hover::Link) {
            c.draw_line(lr.0, lr.1 + 19.5, lr.0 + lr.2, lr.1 + 19.5, 1.0, color);
        }
    }
}

fn draw_main_texts(c: &Canvas, st: &UiState<'_>, pal: &Palette) {
    // ---- 状态卡 ----
    let (state_text, sub, count_text) = hero_texts(st);
    let state_color = match st.state {
        STATE_RUNNING => pal.success,
        STATE_DELAYING => pal.warn,
        _ => pal.text,
    };
    c.text(&state_text, 124.0, 78.0, 252.0, 26.0, 18.0, WEIGHT_BOLD, state_color, Align::Left, true);
    c.text(&sub, 124.0, 106.0, 252.0, 17.0, 12.0, WEIGHT_REGULAR, pal.muted, Align::Left, true);
    c.text(&count_text, 124.0, 125.0, 252.0, 17.0, 12.0, WEIGHT_REGULAR, pal.text2, Align::Left, true);

    // ---- 连点目标卡 ----
    c.text("连点目标", 37.0, 183.0, 200.0, 18.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    c.text("连点按键", 37.0, 207.0, 165.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    c.text("键盘或鼠标键（含侧键）", 37.0, 227.0, 170.0, 17.0, 11.5, WEIGHT_REGULAR, pal.muted, Align::Left, true);
    draw_capture_text(c, pal, TARGET_BOX, st, 0, key_name(st.cfg.target));

    // ---- 连点节奏卡 ----
    c.text("连点节奏", 37.0, 289.0, 200.0, 18.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    let labels = ["频率", "按下时长", "随机抖动", "启动延迟"];
    let values = [
        format!("{} 次/秒", st.cfg.cps),
        format!("{} ms", st.cfg.hold_ms),
        fmt_jitter(st.cfg.jitter_pct),
        fmt_delay_label(st.cfg.delay_s),
    ];
    for i in 0..4 {
        let cy = SLIDER_CENTERS_Y[i];
        c.text(labels[i], 37.0, cy - 31.0, 180.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
        c.text(&values[i], 255.0, cy - 30.0, 120.0, 19.0, 12.5, WEIGHT_BOLD, pal.accent, Align::Right, false);
    }

    // ---- 全局快捷键卡 ----
    c.text("全局快捷键", 37.0, 540.0, 200.0, 18.0, 11.5, WEIGHT_BOLD, pal.muted, Align::Left, false);
    c.text("启动 / 暂停", 37.0, 565.0, 165.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    c.text("按一下开始，再按一下暂停", 37.0, 585.0, 170.0, 17.0, 11.5, WEIGHT_REGULAR, pal.muted, Align::Left, true);
    draw_capture_text(c, pal, HOTKEY_BOX, st, 1, key_name(st.cfg.hotkey));
    c.text("紧急停止", 37.0, 615.0, 165.0, 20.0, 13.5, WEIGHT_SEMIBOLD, pal.text, Align::Left, false);
    c.text("随时强制停止并复位按键", 37.0, 635.0, 170.0, 17.0, 11.5, WEIGHT_REGULAR, pal.muted, Align::Left, true);
    draw_capture_text(c, pal, STOP_BOX, st, 2, key_name(st.cfg.stop_key));
}

fn draw_capture_text(c: &Canvas, pal: &Palette, rect: (f32, f32, f32, f32), st: &UiState<'_>, slot: u8, normal: String) {
    let (text, color) = if st.capture_slot == Some(slot) {
        (format!("请按键… {:.1}s", st.capture_remaining.max(0.0)), pal.accent)
    } else {
        (normal, pal.text)
    };
    c.text(&text, rect.0, rect.1, rect.2, rect.3, 13.5, WEIGHT_SEMIBOLD, color, Align::Center, true);
}

/// 主窗口逻辑尺寸（给定缩放）。
pub fn window_size(scale: f32) -> (i32, i32) {
    ((W * scale).round() as i32, (H * scale).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycodes::{DEFAULT_HOTKEY, DEFAULT_STOP, DEFAULT_TARGET};

    fn state(cfg: &Config) -> UiState<'_> {
        UiState {
            pal: &crate::theme::LIGHT,
            scale: 1.0,
            cfg,
            page: Page::Main,
            state: STATE_IDLE,
            count: 0,
            remaining_delay: 0.0,
            hint: "",
            hint_tone: Tone::Muted,
            admin: true,
            capture_slot: None,
            capture_remaining: 0.0,
            hover: None,
            pressed: None,
            whitelist_scroll: 0,
            whitelist_visuals: &[],
            whitelist_keys: &[],
            running: &[],
            running_scroll: 0,
        }
    }

    fn hit(x: f32, y: f32, admin: bool, page: Page, wl: usize, wls: usize) -> Option<Hover> {
        hit_test(x, y, 1.0, admin, page, wl, wls, 0, 0)
    }

    fn hit_running(x: f32, y: f32, rl: usize, rs: usize) -> Option<Hover> {
        hit_test(x, y, 1.0, true, Page::Running, 0, 0, rl, rs)
    }

    #[test]
    fn idle_texts_match_legacy() {
        let cfg = Config::default();
        let st = state(&cfg);
        let (h, s, c) = hero_texts(&st);
        assert_eq!(h, "待机中");
        assert_eq!(s, "按 F8 开始 / 暂停 · 急停 F9");
        assert_eq!(c, "空格 Space · 20 次/秒 · 抖动 ±10%");
        assert_eq!(st.cfg.target, DEFAULT_TARGET);
        assert_eq!(st.cfg.hotkey, DEFAULT_HOTKEY);
        assert_eq!(st.cfg.stop_key, DEFAULT_STOP);
    }

    #[test]
    fn active_texts_match_legacy() {
        let mut cfg = Config::default();
        cfg.target = 0x87; // F24
        cfg.cps = 20;
        cfg.hold_ms = 10;
        cfg.jitter_pct = 10;
        let mut st = state(&cfg);
        st.state = STATE_RUNNING;
        st.count = 7;
        let (h, s, c) = hero_texts(&st);
        assert_eq!(h, "运行中 · 20 次/秒");
        assert_eq!(s, "F24 · 按下 10 ms · 抖动 ±10%");
        assert_eq!(c, "本次已连点 7 次");

        let mut cfg_delay = cfg.clone();
        cfg_delay.jitter_pct = 0;
        let mut st = state(&cfg_delay);
        st.state = STATE_DELAYING;
        st.remaining_delay = 0.46;
        let (h, s, _) = hero_texts(&st);
        assert_eq!(h, "准备中 · 0.5 秒后开始");
        assert_eq!(s, "F24 · 按下 10 ms");
    }

    #[test]
    fn slider_ratios() {
        let mut cfg = Config::default();
        assert!((slider_ratio(&cfg, 0) - 19.0 / 49.0).abs() < 1e-6);
        assert!((slider_ratio(&cfg, 1) - 9.0 / 44.0).abs() < 1e-6);
        assert!((slider_ratio(&cfg, 2) - 0.2).abs() < 1e-6);
        assert!((slider_ratio(&cfg, 3) - 0.1).abs() < 1e-6); // 0.5s / 5.0s
        cfg.delay_s = 0.1;
        assert!((slider_ratio(&cfg, 3) - 0.02).abs() < 1e-6);
        cfg.delay_s = 5.0;
        assert_eq!(slider_ratio(&cfg, 3), 1.0);
        cfg.delay_s = 0.0;
        assert_eq!(slider_ratio(&cfg, 3), 0.0);
        cfg.cps = 1;
        cfg.hold_ms = 200;
        assert_eq!(slider_ratio(&cfg, 1), 1.0);
    }

    #[test]
    fn admin_hint_width_reserves_admin_label() {
        let hint_w = hint_text_width(1.0, true);
        let admin_w = measure_text_logical(1.0, ADMIN_TEXT, 11.5, WEIGHT_REGULAR);
        assert!(hint_w >= 60.0);
        assert!(HINT_BOX.0 + hint_w + 8.0 <= 390.0 - admin_w + 0.01);
    }

    #[test]
    fn hit_regions_do_not_overlap_actions() {
        // 设置 / 最小化 / 关闭按钮互不重叠
        assert!(SETTINGS_BOX.0 + SETTINGS_BOX.2 <= MIN_BOX.0);
        assert!(MIN_BOX.0 + MIN_BOX.2 <= CLOSE_BOX.0);
        assert_eq!(hit(375.0, 29.0, true, Page::Main, 0, 0), Some(Hover::Close));
        assert_eq!(hit(340.0, 29.0, true, Page::Main, 0, 0), Some(Hover::Min));
        assert_eq!(hit(298.0, 29.0, true, Page::Main, 0, 0), Some(Hover::Settings));
        assert_eq!(hit(298.0, 29.0, true, Page::Settings, 0, 0), Some(Hover::Settings));
        assert_eq!(hit(298.0, 29.0, true, Page::Running, 0, 0), Some(Hover::Settings));
        assert_eq!(hit(72.0, 108.0, true, Page::Main, 0, 0), Some(Hover::Hero));
        assert_eq!(hit(300.0, 230.0, true, Page::Main, 0, 0), Some(Hover::Target));
        assert_eq!(hit(300.0, 586.0, true, Page::Main, 0, 0), Some(Hover::Hotkey));
        assert_eq!(hit(300.0, 636.0, true, Page::Main, 0, 0), Some(Hover::Stop));
        assert_eq!(hit(200.0, 343.5, true, Page::Main, 0, 0), Some(Hover::Slider(0)));
        assert_eq!(hit(200.0, 490.5, true, Page::Main, 0, 0), Some(Hover::Slider(3)));
        assert_eq!(hit(200.0, 690.0, true, Page::Main, 0, 0), None);
        // 未提权时底栏右侧链接可点
        let lr = link_rect(1.0);
        assert_eq!(hit(lr.0 + 5.0, 690.0, false, Page::Main, 0, 0), Some(Hover::Link));
    }

    #[test]
    fn settings_layout_aligns_with_main_and_hit_regions_work() {
        // 设置页顶部和底部与主页卡片对齐
        assert_eq!(SOUND_TOGGLE_BOX.1, 84.0);
        assert_eq!(STORY_TOGGLE_BOX.1, 163.0);
        assert_eq!(ADD_FILE_BOX.1, 302.0);
        assert_eq!(LIST_Y, 339.0);
        let list_bottom = LIST_Y + VISIBLE_ROWS as f32 * ROW_H + (VISIBLE_ROWS - 1) as f32 * ROW_GAP;
        assert!(list_bottom <= 672.0 && list_bottom > 630.0);
        assert_eq!(hit(340.0, 99.0, true, Page::Settings, 0, 0), Some(Hover::SoundToggle));
        assert_eq!(hit(340.0, 178.0, true, Page::Settings, 0, 0), Some(Hover::StoryToggle));
        assert_eq!(hit(340.0, 267.0, true, Page::Settings, 0, 0), Some(Hover::WhitelistToggle));
        assert_eq!(hit(249.0, 316.0, true, Page::Settings, 0, 0), Some(Hover::AddFile));
        assert_eq!(hit(334.0, 316.0, true, Page::Settings, 0, 0), Some(Hover::AddRunning));
        // 列表为空时行区域不可点
        assert_eq!(hit(330.0, 360.0, true, Page::Settings, 0, 0), None);
        // 列表有 9 项且滚动到 3：第 0 行显示第 3 项，移除命中绝对索引 3
        let (bx, by, bw, bh) = whitelist_remove_rect(0);
        assert_eq!(
            hit(bx + bw / 2.0, by + bh / 2.0, true, Page::Settings, 9, 3),
            Some(Hover::RemoveProgram(3))
        );
        assert_eq!(max_whitelist_scroll(9), 3);
        assert_eq!(max_whitelist_scroll(3), 0);
        // 窄滚动条右侧热区可命中并拖动
        assert_eq!(hit(382.0, 360.0, true, Page::Settings, 9, 0), Some(Hover::Scrollbar));
        assert_eq!(hit(376.0, 360.0, true, Page::Settings, 9, 0), None);
        // 行右边缘点击不应被滚动条热区吞掉
        assert_eq!(
            hit(LIST_X + LIST_W - 6.0, LIST_Y + 20.0, true, Page::Settings, 9, 0),
            None
        );
    }

    #[test]
    fn running_picker_hit_regions_and_scroll() {
        // 刷新按钮已移除，头部区域不再可点
        assert_eq!(hit_running(340.0, 98.0, 0, 0), None);
        assert_eq!(hit_running(200.0, 180.0, 0, 0), None);
        assert_eq!(hit_running(200.0, 180.0, 12, 0), Some(Hover::RunningRow(0)));
        let (rx, ry, rw, rh) = running_row_rect(0);
        assert_eq!(
            hit_running(rx + rw / 2.0, ry + rh / 2.0, 12, 3),
            Some(Hover::RunningRow(3))
        );
        assert_eq!(max_running_scroll(12), 3);
        assert_eq!(max_running_scroll(9), 0);
        // 滚动条可命中，且滑块随滚动位置上下移动
        assert_eq!(hit_running(382.0, 180.0, 12, 0), Some(Hover::Scrollbar));
        assert_eq!(hit_running(376.0, 180.0, 12, 0), None);
        let top = scroll_metrics(12, RUNNING_VISIBLE_ROWS, 0, RUNNING_LIST_Y).unwrap();
        let bottom = scroll_metrics(12, RUNNING_VISIBLE_ROWS, 3, RUNNING_LIST_Y).unwrap();
        assert_eq!(top.max_scroll, 3);
        assert!(top.travel > 0.0);
        assert!((top.thumb_y - RUNNING_LIST_Y).abs() < 0.01);
        assert!((bottom.thumb_y - (RUNNING_LIST_Y + top.travel)).abs() < 0.01);
        // 图标、标题、路径与右侧标签留出合理间距
        let (rx, _, rw, _) = running_row_rect(0);
        assert!(rx + ROW_TEXT_X > rx + ROW_ICON_X + ROW_ICON_SIZE);
        let tag_x = rx + rw - 10.0 - ROW_PILL_W;
        assert!(rx + ROW_TEXT_X + ROW_TEXT_W <= tag_x - 4.0);
    }
}