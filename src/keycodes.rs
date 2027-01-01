//! 键位 ID 统一编码空间。
//!
//! - 键盘按键：直接使用 Windows 虚拟键码 VK（1..254）
//! - 鼠标按键：使用 0x2001..0x2005 的伪键码

pub const MOUSE_L: u32 = 0x2001;
pub const MOUSE_R: u32 = 0x2002;
pub const MOUSE_M: u32 = 0x2003;
pub const MOUSE_X1: u32 = 0x2004;
pub const MOUSE_X2: u32 = 0x2005;

pub const DEFAULT_TARGET: u32 = 0x20; // 空格
pub const DEFAULT_HOTKEY: u32 = 0x77; // F8
pub const DEFAULT_STOP: u32 = 0x78; // F9

pub fn is_valid_key(key_id: u32) -> bool {
    matches!(key_id, MOUSE_L | MOUSE_R | MOUSE_M | MOUSE_X1 | MOUSE_X2) || (1..=254).contains(&key_id)
}

/// 可作为启停 / 急停热键：任意键盘键 + 鼠标中键 / 侧键 X1 / X2。
/// 鼠标左键 / 右键不能做热键：热键会吞掉事件，左右键做热键会让所有正常点击失效。
pub fn is_hotkey_allowed(key_id: u32) -> bool {
    is_valid_key(key_id) && key_id != MOUSE_L && key_id != MOUSE_R
}

pub fn key_name(key_id: u32) -> String {
    let fixed = match key_id {
        MOUSE_L => "鼠标左键",
        MOUSE_R => "鼠标右键",
        MOUSE_M => "鼠标中键",
        MOUSE_X1 => "鼠标侧键 X1",
        MOUSE_X2 => "鼠标侧键 X2",
        0x08 => "退格 Backspace",
        0x09 => "Tab",
        0x0C => "小键盘 5",
        0x0D => "回车 Enter",
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0x13 => "Pause",
        0x14 => "CapsLock",
        0x1B => "Esc",
        0x20 => "空格 Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "← 左方向键",
        0x26 => "↑ 上方向键",
        0x27 => "→ 右方向键",
        0x28 => "↓ 下方向键",
        0x2C => "PrintScreen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B => "左 Win",
        0x5C => "右 Win",
        0x5D => "菜单键",
        0x5F => "睡眠",
        0x6A => "小键盘 *",
        0x6B => "小键盘 +",
        0x6D => "小键盘 -",
        0x6E => "小键盘 .",
        0x6F => "小键盘 /",
        0x90 => "NumLock",
        0x91 => "ScrollLock",
        0xA0 => "左 Shift",
        0xA1 => "右 Shift",
        0xA2 => "左 Ctrl",
        0xA3 => "右 Ctrl",
        0xA4 => "左 Alt",
        0xA5 => "右 Alt",
        0xA6 => "浏览器后退",
        0xA7 => "浏览器前进",
        0xA8 => "浏览器刷新",
        0xA9 => "浏览器停止",
        0xAA => "浏览器搜索",
        0xAB => "浏览器收藏",
        0xAC => "浏览器主页",
        0xAD => "静音",
        0xAE => "音量 -",
        0xAF => "音量 +",
        0xB0 => "下一曲",
        0xB1 => "上一曲",
        0xB2 => "停止播放",
        0xB3 => "播放 / 暂停",
        0xB4 => "打开邮箱",
        0xB5 => "选择媒体",
        0xB6 => "启动应用 1",
        0xB7 => "启动应用 2",
        0xBA => "; 分号",
        0xBB => "= 等号",
        0xBC => ", 逗号",
        0xBD => "- 减号",
        0xBE => ". 句点",
        0xBF => "/ 斜杠",
        0xC0 => "` 反引号",
        0xDB => "[ 左括号",
        0xDC => "\\ 反斜杠",
        0xDD => "] 右括号",
        0xDE => "' 引号",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_string();
    }
    if (0x41..=0x5A).contains(&key_id) {
        return ((b'A' + (key_id - 0x41) as u8) as char).to_string();
    }
    if (0x30..=0x39).contains(&key_id) {
        return ((b'0' + (key_id - 0x30) as u8) as char).to_string();
    }
    if (0x60..=0x69).contains(&key_id) {
        return format!("小键盘 {}", key_id - 0x60);
    }
    if (0x70..=0x87).contains(&key_id) {
        return format!("F{}", key_id - 0x70 + 1);
    }
    if (1..=254).contains(&key_id) {
        return format!("按键 0x{key_id:02X}");
    }
    "未设置".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_legacy() {
        assert_eq!(key_name(MOUSE_X1), "鼠标侧键 X1");
        assert_eq!(key_name(0x20), "空格 Space");
        assert_eq!(key_name(0x41), "A");
        assert_eq!(key_name(0x70), "F1");
        assert_eq!(key_name(0x87), "F24");
        assert_eq!(key_name(0x60), "小键盘 0");
        assert_eq!(key_name(0x01), "按键 0x01");
        assert_eq!(key_name(0), "未设置");
        assert_eq!(key_name(0x9999), "未设置");
    }

    #[test]
    fn validation_and_mouse_button_guard() {
        assert!(is_valid_key(0x20));
        assert!(is_valid_key(MOUSE_L));
        assert!(is_valid_key(MOUSE_X2));
        assert!(!is_valid_key(0));
        assert!(!is_valid_key(255));
        assert!(!is_valid_key(0x2006));
        // 左键/右键可作连点目标，但绝不能作热键
        assert!(!is_hotkey_allowed(MOUSE_L));
        assert!(!is_hotkey_allowed(MOUSE_R));
        assert!(is_hotkey_allowed(MOUSE_M));
        assert!(is_hotkey_allowed(MOUSE_X1));
        assert!(is_hotkey_allowed(MOUSE_X2));
        assert!(is_hotkey_allowed(0x77));
        assert!(!is_hotkey_allowed(255));
    }
}