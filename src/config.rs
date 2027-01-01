//! 配置读写：便携式，固定读写 exe 同目录下的 config.json。
//! 损坏或越界时自动回退 / 修正默认值（规则与 KeyPulse v1.0.6 的 config.py 一致）。

use crate::engine::{hold_upper_bound, MAX_DELAY_S};
use crate::json::{self, Json};
use crate::keycodes::{is_hotkey_allowed, is_valid_key, DEFAULT_HOTKEY, DEFAULT_STOP, DEFAULT_TARGET};
use crate::winapi;

pub const CONFIG_FILE: &str = "config.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub target: u32,
    pub cps: i32,
    pub hold_ms: i32,
    pub jitter_pct: i32,
    pub delay_s: f64,
    pub hotkey: u32,
    pub stop_key: u32,
    pub sound_enabled: bool,
    pub whitelist_enabled: bool,
    pub story_mode: bool,
    pub whitelist: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            target: DEFAULT_TARGET,
            cps: 20,
            hold_ms: 10,
            jitter_pct: 10,
            delay_s: 0.5,
            hotkey: DEFAULT_HOTKEY,
            stop_key: DEFAULT_STOP,
            sound_enabled: true,
            whitelist_enabled: false,
            story_mode: false,
            whitelist: Vec::new(),
        }
    }
}

/// 白名单路径比较键：去首尾空白/引号、去掉 `\\?\` 前缀、统一斜杠并转小写。
pub fn normalize_path_key(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"').trim();
    let (prefix, rest) = if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\") {
        (r"\\", rest)
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        ("", rest)
    } else {
        ("", trimmed)
    };
    let mut out = String::with_capacity(prefix.len() + rest.len());
    out.push_str(prefix);
    for ch in rest.chars() {
        let ch = if ch == '/' { '\\' } else { ch };
        for lower in ch.to_lowercase() {
            out.push(lower);
        }
    }
    out
}

#[cfg(test)]
pub fn whitelist_contains(list: &[String], path: &str) -> bool {
    let key = normalize_path_key(path);
    !key.is_empty() && list.iter().any(|p| normalize_path_key(p) == key)
}

/// 从 JSON 数字或数字字符串取有限浮点值；其他类型 / NaN / 无穷返回 None。
fn numeric(v: &Json) -> Option<f64> {
    let n = match v {
        Json::Num(n) => *n,
        Json::Str(t) => t.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// 饱和转换到 u32，避免 `as i64 as u32` 的回绕（例如 2^32 + 65 变成合法键 65）。
fn to_u32_sat(n: f64) -> u32 {
    if n <= 0.0 {
        0
    } else if n >= u32::MAX as f64 {
        u32::MAX
    } else {
        n.trunc() as u32
    }
}

/// 饱和转换到 i32。
fn to_i32_sat(n: f64) -> i32 {
    if n <= i32::MIN as f64 {
        i32::MIN
    } else if n >= i32::MAX as f64 {
        i32::MAX
    } else {
        n.trunc() as i32
    }
}

impl Config {
    /// 解析 JSON 并做越界/冲突修正；任何读取或解析异常都回退默认值。
    pub fn from_json_str(s: Option<&str>) -> Config {
        let mut cfg = Config::default();
        let Some(Json::Object(items)) = s.and_then(json::parse) else {
            return cfg.sanitize();
        };
        for (k, v) in items {
            match k.as_str() {
                "target" => {
                    if let Some(n) = numeric(&v) {
                        cfg.target = to_u32_sat(n);
                    }
                }
                "cps" => {
                    if let Some(n) = numeric(&v) {
                        cfg.cps = to_i32_sat(n);
                    }
                }
                "hold_ms" => {
                    if let Some(n) = numeric(&v) {
                        cfg.hold_ms = to_i32_sat(n);
                    }
                }
                "jitter_pct" => {
                    if let Some(n) = numeric(&v) {
                        cfg.jitter_pct = to_i32_sat(n);
                    }
                }
                "delay_s" => {
                    if let Some(n) = numeric(&v) {
                        cfg.delay_s = n;
                    }
                }
                "hotkey" => {
                    if let Some(n) = numeric(&v) {
                        cfg.hotkey = to_u32_sat(n);
                    }
                }
                "stop_key" => {
                    if let Some(n) = numeric(&v) {
                        cfg.stop_key = to_u32_sat(n);
                    }
                }
                "sound_enabled" => {
                    if let Json::Bool(b) = v {
                        cfg.sound_enabled = b;
                    }
                }
                "whitelist_enabled" => {
                    if let Json::Bool(b) = v {
                        cfg.whitelist_enabled = b;
                    }
                }
                "story_mode" => {
                    if let Json::Bool(b) = v {
                        cfg.story_mode = b;
                    }
                }
                "whitelist" => {
                    if let Json::Array(items) = v {
                        cfg.whitelist.clear();
                        for item in items {
                            if let Json::Str(s) = item {
                                cfg.whitelist.push(s);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        cfg.sanitize()
    }

    pub fn sanitize(mut self) -> Config {
        self.cps = self.cps.clamp(1, 50);
        let upper = hold_upper_bound(self.cps as f32);
        self.hold_ms = self.hold_ms.clamp(1, upper);
        self.jitter_pct = self.jitter_pct.clamp(0, 50);
        // 启动延迟：0..5 秒，按 0.1 秒步进取整
        if !self.delay_s.is_finite() {
            self.delay_s = 0.0;
        }
        self.delay_s = (self.delay_s.clamp(0.0, MAX_DELAY_S) * 10.0).round() / 10.0;
        if !is_hotkey_allowed(self.hotkey) {
            self.hotkey = DEFAULT_HOTKEY;
        }
        if !is_hotkey_allowed(self.stop_key) {
            self.stop_key = DEFAULT_STOP;
        }
        if self.hotkey == self.stop_key {
            self.stop_key = if self.hotkey != DEFAULT_STOP { DEFAULT_STOP } else { DEFAULT_HOTKEY };
        }
        if !is_valid_key(self.target) {
            self.target = DEFAULT_TARGET;
        }
        if self.target == self.hotkey || self.target == self.stop_key {
            for cand in [DEFAULT_TARGET, 0x41, 0x4D] {
                if cand != self.hotkey && cand != self.stop_key {
                    self.target = cand;
                    break;
                }
            }
        }
        let mut clean: Vec<String> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for raw in std::mem::take(&mut self.whitelist) {
            let path = raw.trim().trim_matches('"').trim().to_string();
            if path.is_empty() {
                continue;
            }
            if seen.insert(normalize_path_key(&path)) {
                clean.push(path);
            }
        }
        self.whitelist = clean;
        self
    }

    pub fn to_json_string(&self) -> String {
        let delay = format!("{:.1}", self.delay_s);
        let mut whitelist = String::new();
        for (i, path) in self.whitelist.iter().enumerate() {
            if i > 0 {
                whitelist.push_str(", ");
            }
            whitelist.push_str(&json::escape(path));
        }
        format!(
            "{{\n  \"target\": {},\n  \"cps\": {},\n  \"hold_ms\": {},\n  \"jitter_pct\": {},\n  \"delay_s\": {},\n  \"hotkey\": {},\n  \"stop_key\": {},\n  \"sound_enabled\": {},\n  \"whitelist_enabled\": {},\n  \"story_mode\": {},\n  \"whitelist\": [{}]\n}}",
            self.target,
            self.cps,
            self.hold_ms,
            self.jitter_pct,
            delay,
            self.hotkey,
            self.stop_key,
            self.sound_enabled,
            self.whitelist_enabled,
            self.story_mode,
            whitelist
        )
    }
}

/// 便携式配置路径：exe 同目录 config.json。
pub fn config_path() -> std::path::PathBuf {
    winapi::exe_dir().join(CONFIG_FILE)
}

pub fn load() -> Config {
    let text = std::fs::read_to_string(config_path()).ok();
    Config::from_json_str(text.as_deref())
}

pub fn save(cfg: &Config) -> Result<(), ()> {
    let path = config_path();
    let tmp = path.with_extension("json.tmp");
    let data = cfg.to_json_string();
    std::fs::write(&tmp, data.as_bytes()).map_err(|_| ())?;
    if winapi::replace_file(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycodes::{MOUSE_M, MOUSE_R, MOUSE_X1, MOUSE_X2};

    #[test]
    fn defaults_and_roundtrip() {
        let c = Config::default();
        let parsed = Config::from_json_str(Some(&c.to_json_string()));
        assert_eq!(parsed, c);
        let parsed = Config::from_json_str(None);
        assert_eq!(parsed, c);
        let parsed = Config::from_json_str(Some("{not json"));
        assert_eq!(parsed, c);
        // 记事本保存的 UTF-8 BOM 不能导致配置整份回退默认
        let parsed = Config::from_json_str(Some("\u{feff}{\"cps\":22}"));
        assert_eq!(parsed.cps, 22);
    }

    #[test]
    fn sanitize_clamps_and_fixes_conflicts() {
        let raw = r#"{"target":32,"cps":50,"hold_ms":200,"jitter_pct":99,"delay_s":3.3,
            "hotkey":8193,"stop_key":120,"theme":"neon","tray_hint_shown":true}"#;
        // hotkey 8193 = 鼠标左键 -> 回退 F8；target 是空格时保留
        let c = Config::from_json_str(Some(raw));
        assert_eq!(c.cps, 50);
        assert_eq!(c.hold_ms, 18); // 50 CPS 周期 20ms * 0.9
        assert_eq!(c.jitter_pct, 50);
        assert_eq!(c.delay_s, 3.3);
        let mut clamped = Config::default();
        clamped.delay_s = 5.74;
        let clamped = clamped.sanitize();
        assert_eq!(clamped.delay_s, 5.0);
        assert_eq!(c.hotkey, DEFAULT_HOTKEY);
        assert_eq!(c.stop_key, 0x78);
        assert_eq!(c.target, 0x20);
        assert!(c.sound_enabled);
        assert!(!c.whitelist_enabled);
        assert!(!c.story_mode);
        assert!(c.whitelist.is_empty());

        // 右键作急停同样被重置
        let c = Config::from_json_str(Some(&format!(r#"{{"hotkey":{},"stop_key":{}}}"#, MOUSE_X1, MOUSE_R)));
        assert_eq!(c.hotkey, MOUSE_X1);
        assert_eq!(c.stop_key, DEFAULT_STOP);

        // 热键与急停相同：急停改 F9（若热键已是 F9 则改 F8）
        let c = Config::from_json_str(Some(r#"{"hotkey":120,"stop_key":120}"#));
        assert_eq!(c.hotkey, 120);
        assert_eq!(c.stop_key, DEFAULT_HOTKEY);

        // 连点按键与热键冲突：依次尝试 空格 -> A -> M
        let c = Config::from_json_str(Some(r#"{"target":119,"hotkey":119,"stop_key":120}"#));
        assert_eq!(c.target, 0x20);
        let c = Config::from_json_str(Some(r#"{"target":120,"hotkey":119,"stop_key":120}"#));
        assert_eq!(c.target, 0x20);
        let c = Config::from_json_str(Some(r#"{"target":32,"hotkey":32,"stop_key":120}"#));
        assert_eq!(c.target, 0x41);
        let c = Config::from_json_str(Some(r#"{"target":65,"hotkey":32,"stop_key":65}"#));
        assert_eq!(c.target, 77); // 空格/ A 被占，落到 M
        let c = Config::from_json_str(Some(r#"{"target":77,"hotkey":32,"stop_key":77}"#));
        assert_eq!(c.target, 65); // 空格被占，落到 A
        // 三键互占：两个冲突键最多占掉三个候选中的两个，剩余候选必然可用
        let c = Config::from_json_str(Some(r#"{"target":77,"hotkey":32,"stop_key":65}"#));
        assert_eq!(c.target, 77);
    }

    #[test]
    fn huge_or_negative_numbers_do_not_wrap() {
        // 2^32 + 65 / 2^32 + 15 不能被截断回绕成合法值 65 / 15
        let c = Config::from_json_str(Some(r#"{"target":4294967361,"hotkey":4294967415,"cps":4294967311}"#));
        assert_eq!(c.target, DEFAULT_TARGET);
        assert_eq!(c.hotkey, DEFAULT_HOTKEY);
        assert_eq!(c.cps, 50);
        // 负数不能回绕成合法键 / 正数
        let c = Config::from_json_str(Some(r#"{"target":-4294967295,"stop_key":-1,"cps":-5,"delay_s":"NaN"}"#));
        assert_eq!(c.target, DEFAULT_TARGET);
        assert_eq!(c.stop_key, DEFAULT_STOP);
        assert_eq!(c.cps, 1);
        assert_eq!(c.delay_s, 0.5);
    }

    #[test]
    fn unknown_legacy_field_ignored() {
        let c = Config::from_json_str(Some(r#"{"cps":20,"tray_hint_shown":true,"theme":"dark"}"#));
        assert_eq!(c.cps, 20);
        assert!(c.delay_s == 0.5);
        assert!(c.sound_enabled);
        assert!(!c.whitelist_enabled);
        assert!(!c.story_mode);
        assert!(c.whitelist.is_empty());
    }

    #[test]
    fn sound_and_whitelist_roundtrip_and_sanitize() {
        let mut c = Config::default();
        c.sound_enabled = false;
        c.whitelist_enabled = true;
        c.story_mode = true;
        c.whitelist = vec![
            r"C:\Games\Demo.exe".to_string(),
            r"c:/games/demo.EXE".to_string(),
            "  ".to_string(),
            r"\\?\C:\Tools\Other.exe".to_string(),
        ];
        let c = c.sanitize();
        assert_eq!(c.whitelist.len(), 2);
        assert_eq!(c.whitelist[0], r"C:\Games\Demo.exe");
        assert_eq!(c.whitelist[1], r"\\?\C:\Tools\Other.exe");
        let parsed = Config::from_json_str(Some(&c.to_json_string()));
        assert_eq!(parsed, c);
        assert!(whitelist_contains(&parsed.whitelist, r"C:\GAMES\demo.exe"));
        assert!(whitelist_contains(&parsed.whitelist, r"C:\Tools\OTHER.EXE"));
        assert!(!whitelist_contains(&parsed.whitelist, r"C:\Games\Other.exe"));
        // 字段类型不合法时保留默认值，不影响其他配置
        let bad = Config::from_json_str(Some(
            r#"{"sound_enabled":"no","whitelist_enabled":0,"story_mode":"yes","whitelist":[123,null,"C:\\A.exe"]}"#,
        ));
        assert!(bad.sound_enabled);
        assert!(!bad.whitelist_enabled);
        assert!(!bad.story_mode);
        assert_eq!(bad.whitelist, vec![r"C:\A.exe".to_string()]);
        let parsed = Config::from_json_str(Some(r#"{"story_mode":true}"#));
        assert!(parsed.story_mode);
        let legacy = Config::from_json_str(Some(r#"{"cps":20}"#));
        assert!(!legacy.story_mode);
    }

    #[test]
    fn mouse_side_buttons_allowed_as_hotkeys() {
        let c = Config::from_json_str(Some(&format!(r#"{{"hotkey":{},"stop_key":{}}}"#, MOUSE_X2, MOUSE_M)));
        assert_eq!(c.hotkey, MOUSE_X2);
        assert_eq!(c.stop_key, MOUSE_M);
    }
}