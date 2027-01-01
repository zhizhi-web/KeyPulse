//! GDI+ 形状绘制 + GDI 文字 / 双缓冲位图。
//!
//! 主窗口用一块可复用的 32bpp DIB 离屏位图：GDI+ 负责抗锯齿圆角、圆、渐变、路径，
//! GdipFlush 后用 GDI DrawTextW 画中文文字（DirectWrite 之外最稳的方案），最后 BitBlt 上屏。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetDC, ReleaseDC, SelectObject,
    SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DIB_RGB_COLORS,
    DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    HFONT, HGDIOBJ, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    GdipAddPathArc, GdipAddPathLine2, GdipAddPathPolygon, GdipAddPathRectangle, GdipClosePathFigure,
    GdipCreateBitmapFromHICON, GdipCreateFromHDC, GdipCreateLineBrush, GdipCreatePath, GdipCreatePen1,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDisposeImage,
    GdipDrawEllipse, GdipDrawImageRectI, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipFillRectangle, GdipFlush,
    GdipSetInterpolationMode, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup,
    GdiplusStartupInput, FillModeWinding, GpBitmap, GpGraphics, GpImage, GpPath, GpPen,
    InterpolationModeHighQualityBicubic, LineCapRound, LineJoinRound, PixelOffsetModeHighQuality,
    SmoothingModeAntiAlias, UnitPixel, WrapModeTileFlipXY,
};
use windows_sys::Win32::Graphics::GdiPlus::{GdipSetPenLineCap197819, GdipSetPenLineJoin};
use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, HICON, DI_NORMAL};

use crate::winapi::wide;

const FLUSH_SYNC: i32 = 1;
const DT_FLAGS: u32 = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
const SETTEXT_COLORREF_MASK: u32 = 0x00FF_FFFF;

// ---------- GDI+ 生命周期 ----------

pub struct GdiPlusGuard {
    token: usize,
}

impl GdiPlusGuard {
    pub fn init() -> Option<GdiPlusGuard> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token: usize = 0;
        let status = unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
        if status == 0 {
            Some(GdiPlusGuard { token })
        } else {
            None
        }
    }
}

impl Drop for GdiPlusGuard {
    fn drop(&mut self) {
        unsafe {
            GdiplusShutdown(self.token);
        }
    }
}

/// 把 HICON 转为 GDI+ 位图（保留 alpha，可按高质量双三次插值缩放绘制）。
/// 调用方负责通过 `dispose_icon_bitmap` 释放返回值。
pub fn icon_bitmap_from_hicon(hicon: HICON) -> *mut GpBitmap {
    if hicon.is_null() {
        return null_mut();
    }
    let mut bitmap: *mut GpBitmap = null_mut();
    let status = unsafe { GdipCreateBitmapFromHICON(hicon, &mut bitmap) };
    if status == 0 && !bitmap.is_null() {
        bitmap
    } else {
        null_mut()
    }
}

pub fn dispose_icon_bitmap(bitmap: *mut GpBitmap) {
    if !bitmap.is_null() {
        unsafe {
            GdipDisposeImage(bitmap as *mut GpImage);
        }
    }
}

// ---------- 离屏位图 ----------

pub struct Backbuffer {
    pub w: i32,
    pub h: i32,
    mem_dc: isize,
    bmp: isize,
    old: isize,
    bits: *mut u32,
    pub gdip: *mut GpGraphics,
}

impl Backbuffer {
    pub fn new(w: i32, h: i32) -> Option<Backbuffer> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let mem_dc = CreateCompatibleDC(null_mut());
            if mem_dc.is_null() {
                return None;
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                if !bmp.is_null() {
                    DeleteObject(bmp as HGDIOBJ);
                }
                DeleteDC(mem_dc);
                return None;
            }
            let old = SelectObject(mem_dc, bmp as HGDIOBJ);
            let mut gdip: *mut GpGraphics = null_mut();
            if GdipCreateFromHDC(mem_dc, &mut gdip) != 0 || gdip.is_null() {
                SelectObject(mem_dc, old as HGDIOBJ);
                DeleteObject(bmp as HGDIOBJ);
                DeleteDC(mem_dc);
                return None;
            }
            GdipSetSmoothingMode(gdip, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(gdip, PixelOffsetModeHighQuality);
            Some(Backbuffer {
                w,
                h,
                mem_dc: mem_dc as isize,
                bmp: bmp as isize,
                old: old as isize,
                bits: bits as *mut u32,
                gdip,
            })
        }
    }

    /// 保存当前整帧像素到复用缓冲，用于页面切换时做可中断的交叉淡入（crossfade）。
    pub fn snapshot_into(&self, out: &mut Vec<u32>) {
        out.clear();
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 {
            return;
        }
        let len = self.w as usize * self.h as usize;
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(self.bits, len) });
    }

    /// 将旧帧 `previous` 按 `progress`（0=旧帧，1=当前新帧）混合回离屏位图。
    pub fn blend_snapshot(&self, previous: &[u32], progress: f32) {
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 {
            return;
        }
        let len = self.w as usize * self.h as usize;
        if previous.len() != len {
            return;
        }
        let p = progress.clamp(0.0, 1.0);
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        if p <= 0.0 {
            dst.copy_from_slice(previous);
            return;
        }
        if p >= 1.0 {
            return;
        }
        let w_new = (p * 256.0).round() as u32;
        let w_old = 256 - w_new;
        let blend = |n: u32, o: u32| ((n * w_new + o * w_old) >> 8).min(255);
        for (d, &s) in dst.iter_mut().zip(previous.iter()) {
            let b = blend(*d & 0xFF, s & 0xFF);
            let g = blend((*d >> 8) & 0xFF, (s >> 8) & 0xFF);
            let r = blend((*d >> 16) & 0xFF, (s >> 16) & 0xFF);
            *d = 0xFF00_0000 | (r << 16) | (g << 8) | b;
        }
    }

    pub fn mem_dc(&self) -> windows_sys::Win32::Graphics::Gdi::HDC {
        self.mem_dc as windows_sys::Win32::Graphics::Gdi::HDC
    }

    /// 把离屏位图贴到目标 DC（整窗）。主窗口直接复用 BeginPaint 返回的 HDC。
    pub fn present_to(&self, hdc: windows_sys::Win32::Graphics::Gdi::HDC) {
        if hdc.is_null() {
            return;
        }
        unsafe {
            BitBlt(hdc, 0, 0, self.w, self.h, self.mem_dc(), 0, 0, SRCCOPY);
        }
    }

    /// 把离屏位图贴到窗口客户区（弹窗使用）。
    pub fn present(&self, hwnd: HWND) {
        unsafe {
            let hdc = GetDC(hwnd);
            if !hdc.is_null() {
                self.present_to(hdc);
                ReleaseDC(hwnd, hdc);
            }
        }
    }

    /// GDI+ 内容提交，之后才能安全用 GDI 画文字。
    pub fn flush(&self) {
        unsafe {
            GdipFlush(self.gdip, FLUSH_SYNC);
        }
    }
}

impl Drop for Backbuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.gdip.is_null() {
                GdipDeleteGraphics(self.gdip);
            }
            if self.mem_dc != 0 && self.old != 0 {
                SelectObject(self.mem_dc as _, self.old as HGDIOBJ);
            }
            if self.bmp != 0 {
                DeleteObject(self.bmp as HGDIOBJ);
            }
            if self.mem_dc != 0 {
                DeleteDC(self.mem_dc as _);
            }
        }
    }
}

// ---------- 字体缓存与文字绘制 ----------

thread_local! {
    static FONTS: RefCell<HashMap<(i32, u32), isize>> = RefCell::new(HashMap::new());
    /// 文字测量专用 DC，跨调用复用，避免每次测量都 CreateCompatibleDC/DeleteDC
    static MEASURE_DC: RefCell<isize> = const { RefCell::new(0) };
    /// 绘制/测量文字的 UTF-16 临时缓冲：主窗口运行中约 20fps 重绘，
    /// 复用同一块缓冲可避免每段文字都分配一次 Vec 造成堆碎片与私有工作集缓慢抬升
    static TEXT_UTF16: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
}

fn with_wide<R>(text: &str, f: impl FnOnce(&[u16]) -> R) -> R {
    TEXT_UTF16.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        buf.extend(text.encode_utf16());
        buf.push(0);
        f(&buf)
    })
}

fn get_font(px: i32, weight: u32) -> HFONT {
    FONTS.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(h) = map.get(&(px, weight)) {
            return *h as HFONT;
        }
        let face = wide("Microsoft YaHei UI");
        let h = unsafe {
            CreateFontW(
                -px,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                windows_sys::Win32::Graphics::Gdi::DEFAULT_CHARSET as u32,
                windows_sys::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                windows_sys::Win32::Graphics::Gdi::CLEARTYPE_QUALITY as u32,
                windows_sys::Win32::Graphics::Gdi::DEFAULT_PITCH as u32,
                face.as_ptr(),
            )
        };
        // 失败（空句柄）不写入缓存，下次调用可重试
        if !h.is_null() {
            map.insert((px, weight), h as isize);
        }
        h
    })
}

fn measure_dc() -> windows_sys::Win32::Graphics::Gdi::HDC {
    MEASURE_DC.with(|slot| {
        let mut dc = slot.borrow_mut();
        if *dc == 0 {
            *dc = unsafe { CreateCompatibleDC(null_mut()) } as isize;
        }
        *dc as windows_sys::Win32::Graphics::Gdi::HDC
    })
}

pub const WEIGHT_REGULAR: u32 = 400;
pub const WEIGHT_SEMIBOLD: u32 = 600;
pub const WEIGHT_BOLD: u32 = 700;

fn px_of(logical_px: f32, scale: f32) -> i32 {
    (logical_px * scale).round().max(1.0) as i32
}

/// 测量文字宽度（逻辑像素，已除以 scale）。
pub fn measure_text_logical(scale: f32, text: &str, logical_px: f32, weight: u32) -> f32 {
    let px = px_of(logical_px, scale);
    let hfont = get_font(px, weight);
    if hfont.is_null() {
        return 0.0;
    }
    let dc = measure_dc();
    if dc.is_null() {
        return 0.0;
    }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    with_wide(text, |wtext| unsafe {
        let old = SelectObject(dc, hfont as HGDIOBJ);
        DrawTextW(dc, wtext.as_ptr(), -1, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
    });
    rc.right.max(0) as f32 / scale
}

/// 画布：绑定一块 Backbuffer + 缩放系数，所有公开方法接收逻辑坐标。
pub struct Canvas<'a> {
    pub bb: &'a Backbuffer,
    pub s: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl<'a> Canvas<'a> {
    pub fn new(bb: &'a Backbuffer, scale: f32) -> Self {
        Self { bb, s: scale }
    }

    fn x(&self, v: f32) -> f32 {
        v * self.s
    }

    // ----- GDI+ 基础操作 -----

    unsafe fn solid(color: u32) -> *mut windows_sys::Win32::Graphics::GdiPlus::GpBrush {
        let mut solid: *mut windows_sys::Win32::Graphics::GdiPlus::GpSolidFill = null_mut();
        if GdipCreateSolidFill(color, &mut solid) == 0 && !solid.is_null() {
            solid as *mut windows_sys::Win32::Graphics::GdiPlus::GpBrush
        } else {
            null_mut()
        }
    }

    unsafe fn pen(color: u32, width_px: f32) -> *mut GpPen {
        let mut p: *mut GpPen = null_mut();
        if GdipCreatePen1(color, width_px, UnitPixel, &mut p) == 0 {
            p
        } else {
            null_mut()
        }
    }

    unsafe fn round_path(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
        let mut p: *mut GpPath = null_mut();
        if GdipCreatePath(FillModeWinding, &mut p) != 0 || p.is_null() {
            return null_mut();
        }
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        if r <= 0.01 {
            GdipAddPathRectangle(p, x, y, w, h);
        } else {
            let d = r * 2.0;
            GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(p, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(p, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(p, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(p);
        }
        p
    }

    /// 实心圆角矩形（逻辑坐标）。
    pub fn fill_round(&self, lx: f32, ly: f32, lw: f32, lh: f32, lr: f32, color: u32) {
        unsafe {
            let (x, y, w, h, r) = (self.x(lx), self.x(ly), self.x(lw), self.x(lh), self.x(lr));
            let path = self.round_path(x, y, w, h, r);
            if path.is_null() {
                return;
            }
            let brush = Self::solid(color);
            if !brush.is_null() {
                GdipFillPath(self.bb.gdip, brush, path);
                GdipDeleteBrush(brush);
            }
            GdipDeletePath(path);
        }
    }

    /// 圆角矩形描边（逻辑坐标；线宽/位置自动以像素为单位并内缩半像素保证清晰）。
    pub fn stroke_round(&self, lx: f32, ly: f32, lw: f32, lh: f32, lr: f32, width_px: f32, color: u32) {
        unsafe {
            let s = self.s;
            let half = 0.5;
            let x = lx * s + half;
            let y = ly * s + half;
            let w = (lw * s - 1.0).max(0.0);
            let h = (lh * s - 1.0).max(0.0);
            let r = (lr * s - 0.5).max(0.0);
            let path = self.round_path(x, y, w, h, r);
            if path.is_null() {
                return;
            }
            let pen = Self::pen(color, width_px * s);
            if !pen.is_null() {
                GdipSetPenLineJoin(pen, LineJoinRound);
                GdipDrawPath(self.bb.gdip, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        }
    }

    pub fn fill_rect(&self, lx: f32, ly: f32, lw: f32, lh: f32, color: u32) {
        unsafe {
            let brush = Self::solid(color);
            if brush.is_null() {
                return;
            }
            GdipFillRectangle(self.bb.gdip, brush, self.x(lx), self.x(ly), self.x(lw), self.x(lh));
            GdipDeleteBrush(brush);
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, r: f32, color: u32) {
        unsafe {
            let brush = Self::solid(color);
            if brush.is_null() {
                return;
            }
            let (x, y, d) = (self.x(cx - r), self.x(cy - r), self.x(r * 2.0));
            GdipFillEllipse(self.bb.gdip, brush, x, y, d, d);
            GdipDeleteBrush(brush);
        }
    }

    /// 线性渐变圆（左上 → 右下）。
    pub fn fill_circle_gradient(&self, cx: f32, cy: f32, r: f32, c1: u32, c2: u32) {
        unsafe {
            let (x, y, d) = (self.x(cx - r), self.x(cy - r), self.x(r * 2.0));
            let p1 = windows_sys::Win32::Graphics::GdiPlus::PointF { X: x, Y: y };
            let p2 = windows_sys::Win32::Graphics::GdiPlus::PointF { X: x + d, Y: y + d };
            let mut brush: *mut windows_sys::Win32::Graphics::GdiPlus::GpLineGradient = null_mut();
            if GdipCreateLineBrush(&p1, &p2, c1, c2, WrapModeTileFlipXY, &mut brush) != 0 || brush.is_null() {
                self.fill_circle(cx, cy, r, c1);
                return;
            }
            GdipFillEllipse(
                self.bb.gdip,
                brush as *mut windows_sys::Win32::Graphics::GdiPlus::GpBrush,
                x,
                y,
                d,
                d,
            );
            GdipDeleteBrush(brush as *mut windows_sys::Win32::Graphics::GdiPlus::GpBrush);
        }
    }

    /// 线性渐变圆角矩形（共享实现）。`diag = false` 为水平方向（左→右），`true` 为对角线（左上→右下）。
    fn fill_round_gradient(&self, lx: f32, ly: f32, lw: f32, lh: f32, lr: f32, c1: u32, c2: u32, diag: bool) {
        unsafe {
            let s = self.s;
            let (x, y, w, h, r) = (lx * s, ly * s, lw * s, lh * s, lr * s);
            let path = self.round_path(x, y, w, h, r);
            if path.is_null() {
                return;
            }
            let (p1, p2) = if diag {
                (
                    windows_sys::Win32::Graphics::GdiPlus::PointF { X: x, Y: y },
                    windows_sys::Win32::Graphics::GdiPlus::PointF { X: x + w, Y: y + h },
                )
            } else {
                (
                    windows_sys::Win32::Graphics::GdiPlus::PointF { X: x, Y: y + h / 2.0 },
                    windows_sys::Win32::Graphics::GdiPlus::PointF { X: x + w, Y: y + h / 2.0 },
                )
            };
            let mut brush: *mut windows_sys::Win32::Graphics::GdiPlus::GpLineGradient = null_mut();
            if GdipCreateLineBrush(&p1, &p2, c1, c2, WrapModeTileFlipXY, &mut brush) != 0 || brush.is_null() {
                GdipDeletePath(path);
                self.fill_round(lx, ly, lw, lh, lr, c1);
                return;
            }
            GdipFillPath(self.bb.gdip, brush as *mut windows_sys::Win32::Graphics::GdiPlus::GpBrush, path);
            GdipDeleteBrush(brush as *mut windows_sys::Win32::Graphics::GdiPlus::GpBrush);
            GdipDeletePath(path);
        }
    }

    pub fn fill_round_gradient_h(&self, lx: f32, ly: f32, lw: f32, lh: f32, lr: f32, c1: u32, c2: u32) {
        self.fill_round_gradient(lx, ly, lw, lh, lr, c1, c2, false);
    }

    pub fn fill_round_gradient_diag(&self, lx: f32, ly: f32, lw: f32, lh: f32, lr: f32, c1: u32, c2: u32) {
        self.fill_round_gradient(lx, ly, lw, lh, lr, c1, c2, true);
    }

    pub fn draw_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, width_px: f32, color: u32) {
        unsafe {
            let mut p: *mut GpPath = null_mut();
            if GdipCreatePath(FillModeWinding, &mut p) != 0 || p.is_null() {
                return;
            }
            GdipAddPathLine2(
                p,
                [
                    windows_sys::Win32::Graphics::GdiPlus::PointF { X: self.x(x1), Y: self.x(y1) },
                    windows_sys::Win32::Graphics::GdiPlus::PointF { X: self.x(x2), Y: self.x(y2) },
                ]
                .as_ptr(),
                2,
            );
            let pen = Self::pen(color, width_px * self.s);
            if !pen.is_null() {
                GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, 0);
                GdipDrawPath(self.bb.gdip, pen, p);
                GdipDeletePen(pen);
            }
            GdipDeletePath(p);
        }
    }

    /// 圆角三角形（播放图标）：用同色粗描边 + 填充实现圆角顶点。
    pub fn fill_triangle_round(&self, pts: [(f32, f32); 3], color: u32, stroke_px: f32) {
        unsafe {
            let mut p: *mut GpPath = null_mut();
            if GdipCreatePath(FillModeWinding, &mut p) != 0 || p.is_null() {
                return;
            }
            let fpts = [
                windows_sys::Win32::Graphics::GdiPlus::PointF { X: self.x(pts[0].0), Y: self.x(pts[0].1) },
                windows_sys::Win32::Graphics::GdiPlus::PointF { X: self.x(pts[1].0), Y: self.x(pts[1].1) },
                windows_sys::Win32::Graphics::GdiPlus::PointF { X: self.x(pts[2].0), Y: self.x(pts[2].1) },
            ];
            GdipAddPathPolygon(p, fpts.as_ptr(), 3);
            let brush = Self::solid(color);
            if !brush.is_null() {
                GdipFillPath(self.bb.gdip, brush, p);
                GdipDeleteBrush(brush);
            }
            let pen = Self::pen(color, stroke_px * self.s);
            if !pen.is_null() {
                GdipSetPenLineJoin(pen, LineJoinRound);
                GdipDrawPath(self.bb.gdip, pen, p);
                GdipDeletePen(pen);
            }
            GdipDeletePath(p);
        }
    }

    pub fn draw_circle_stroke(&self, cx: f32, cy: f32, r: f32, width_px: f32, color: u32) {
        unsafe {
            let pen = Self::pen(color, width_px * self.s);
            if pen.is_null() {
                return;
            }
            let d = self.x(r * 2.0);
            GdipDrawEllipse(self.bb.gdip, pen, self.x(cx - r), self.x(cy - r), d, d);
            GdipDeletePen(pen);
        }
    }

    // ----- 图标 -----

    /// 用 GDI+ 高质量双三次插值绘制缓存的图标位图（须在 GDI+ 内容 flush 之前调用）。
    pub fn draw_icon_bitmap(&self, bitmap: *mut GpBitmap, lx: f32, ly: f32, logical_size: f32) {
        if bitmap.is_null() {
            return;
        }
        let px = (logical_size * self.s).round().max(1.0) as i32;
        unsafe {
            GdipSetInterpolationMode(self.bb.gdip, InterpolationModeHighQualityBicubic);
            GdipDrawImageRectI(
                self.bb.gdip,
                bitmap as *mut GpImage,
                (lx * self.s).round() as i32,
                (ly * self.s).round() as i32,
                px,
                px,
            );
        }
    }

    /// 在逻辑坐标处按逻辑边长绘制 HICON（必须在 GDI+ 内容 flush 之后调用；仅作兜底）。
    pub fn draw_icon(&self, hicon: HICON, lx: f32, ly: f32, logical_size: f32) {
        if hicon.is_null() {
            return;
        }
        let px = (logical_size * self.s).round().max(1.0) as i32;
        unsafe {
            DrawIconEx(
                self.bb.mem_dc(),
                (lx * self.s).round() as i32,
                (ly * self.s).round() as i32,
                hicon,
                px,
                px,
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
    }

    // ----- GDI 文字 -----

    /// 在逻辑矩形内绘制单行文字。ellipsis 为 true 时超长显示省略号。
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &self,
        text: &str,
        lx: f32,
        ly: f32,
        lw: f32,
        lh: f32,
        logical_px: f32,
        weight: u32,
        color_argb: u32,
        align: Align,
        ellipsis: bool,
    ) {
        if text.is_empty() {
            return;
        }
        let px = px_of(logical_px, self.s);
        let hfont = get_font(px, weight);
        if hfont.is_null() {
            return;
        }
        let mut rc = RECT {
            left: (lx * self.s).round() as i32,
            top: (ly * self.s).round() as i32,
            right: ((lx + lw) * self.s).round() as i32,
            bottom: ((ly + lh) * self.s).round() as i32,
        };
        let mut flags = DT_FLAGS;
        flags |= match align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        if ellipsis {
            flags |= DT_END_ELLIPSIS;
        }
        let dc = self.bb.mem_dc();
        let text_color = colorref(color_argb);
        with_wide(text, |wtext| unsafe {
            let old = SelectObject(dc, hfont as HGDIOBJ);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, text_color);
            DrawTextW(dc, wtext.as_ptr(), -1, &mut rc, flags);
            SelectObject(dc, old);
        });
    }

    /// 提交 GDI+ 绘制结果（调用 GDI 文字之前必须执行）。
    pub fn flush_shapes(&self) {
        self.bb.flush();
    }
}

fn colorref(argb: u32) -> u32 {
    let c = argb & SETTEXT_COLORREF_MASK;
    let r = (c >> 16) & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = c & 0xFF;
    r | (g << 8) | (b << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorref_swaps_red_blue() {
        assert_eq!(colorref(0xFF5A6BFF), 0x00FF6B5A);
        assert_eq!(colorref(0xFFFF5C7A), 0x007A5CFF);
    }
}