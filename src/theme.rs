//! 固定浅色配色（与 KeyPulse v1.0.6 的 theme.py 一致）。

pub const fn rgb(hex: u32) -> u32 {
    0xFF00_0000 | (hex & 0x00FF_FFFF)
}

pub const fn rgba(hex: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | (hex & 0x00FF_FFFF)
}

/// 保留原色 RGB，仅替换 alpha 通道。
pub const fn with_alpha(color: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | (color & 0x00FF_FFFF)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub card: u32,
    pub card_hi: u32,
    pub border: u32,
    pub border_hi: u32,
    pub text: u32,
    pub text2: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_hi: u32,
    pub accent_soft: u32,
    pub capture_bg: u32,
    pub success: u32,
    pub danger: u32,
    pub warn: u32,
    pub track: u32,
    pub menu: u32,
    pub btn_hover: u32,
}

pub const LIGHT: Palette = Palette {
    bg: rgb(0xF3F4F9),
    card: rgb(0xFFFFFF),
    card_hi: rgb(0xF0F2F9),
    border: rgb(0xE1E4EE),
    border_hi: rgb(0xC8CEDF),
    text: rgb(0x171B26),
    text2: rgb(0x404A5E),
    muted: rgb(0x7A8399),
    accent: rgb(0x5A6BFF),
    accent_hi: rgb(0x8A6BFF),
    accent_soft: rgba(0x5A6BFF, 0x1F), // 0.12 * 255 ≈ 31
    capture_bg: rgba(0x5A6BFF, 0x1A),  // 0.10 * 255 ≈ 26
    success: rgb(0x12A86F),
    danger: rgb(0xE54862),
    warn: rgb(0xD9822B),
    track: rgb(0xE3E7F1),
    menu: rgb(0xFFFFFF),
    btn_hover: rgba(0x141E3C, 0x12), // 0.07 * 255 ≈ 18
};

/// 通道亮度缩放（近似 Qt QColor.lighter/darker 的视觉效果）。
pub fn scale_luma(color: u32, factor: f32) -> u32 {
    let a = color & 0xFF00_0000;
    let r = (((color >> 16) & 0xFF) as f32 * factor).clamp(0.0, 255.0) as u32;
    let g = (((color >> 8) & 0xFF) as f32 * factor).clamp(0.0, 255.0) as u32;
    let b = ((color & 0xFF) as f32 * factor).clamp(0.0, 255.0) as u32;
    a | (r << 16) | (g << 8) | b
}