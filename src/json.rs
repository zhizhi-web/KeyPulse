//! 极简 JSON 解析/转义，仅用于读取 config.json（不引入额外依赖，保持 exe 体积）。
//! 解析失败或结构不合法时返回 None，由调用方回退默认配置。

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        // 跳过 Windows 记事本等编辑器可能写入的 UTF-8 BOM，避免整份配置被误判损坏。
        let i = if s.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
        Self { b: s.as_bytes(), i }
    }

    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    fn parse_value(&mut self) -> Option<Json> {
        self.ws();
        let c = *self.b.get(self.i)?;
        match c {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(Json::Str),
            b't' => self.literal(b"true", Json::Bool(true)),
            b'f' => self.literal(b"false", Json::Bool(false)),
            b'n' => self.literal(b"null", Json::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => None,
        }
    }

    fn literal(&mut self, word: &[u8], val: Json) -> Option<Json> {
        if self.b[self.i..].starts_with(word) {
            self.i += word.len();
            Some(val)
        } else {
            None
        }
    }

    fn parse_object(&mut self) -> Option<Json> {
        self.i += 1; // {
        let mut items = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Some(Json::Object(items));
        }
        loop {
            self.ws();
            if self.b.get(self.i) != Some(&b'"') {
                return None;
            }
            let k = self.parse_string()?;
            self.ws();
            if self.b.get(self.i) != Some(&b':') {
                return None;
            }
            self.i += 1;
            let v = self.parse_value()?;
            items.push((k, v));
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Some(Json::Object(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<Json> {
        self.i += 1; // [
        let mut items = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Some(Json::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Some(Json::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Some(out),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let u = self.parse_hex4()?;
                            let cp = if (0xD800..=0xDBFF).contains(&u) {
                                // UTF-16 高代理必须紧跟 `\uXXXX` 低代理，组合成完整码点
                                if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return None;
                                }
                                self.i += 2;
                                let lo = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&lo) {
                                    return None;
                                }
                                0x10000 + (((u as u32 - 0xD800) << 10) | (lo as u32 - 0xDC00))
                            } else if (0xDC00..=0xDFFF).contains(&u) {
                                return None;
                            } else {
                                u as u32
                            };
                            out.push(char::from_u32(cp)?);
                        }
                        _ => return None,
                    }
                }
                c if c < 0x20 => return None,
                _ => {
                    // 原样拷贝 UTF-8 字节序列
                    self.i -= 1;
                    let start = self.i;
                    while self.i < self.b.len() {
                        let x = self.b[self.i];
                        if x == b'"' || x == b'\\' || x < 0x20 {
                            break;
                        }
                        self.i += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.b[start..self.i]).ok()?);
                }
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let hex = self.b.get(self.i..self.i + 4)?;
        let s = std::str::from_utf8(hex).ok()?;
        let u = u16::from_str_radix(s, 16).ok()?;
        self.i += 4;
        Some(u)
    }

    fn parse_number(&mut self) -> Option<Json> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        let digits_start = self.i;
        while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        if self.i == digits_start {
            return None;
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            let frac_start = self.i;
            while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                self.i += 1;
            }
            if self.i == frac_start {
                return None;
            }
        }
        if matches!(self.b.get(self.i), Some(b'e') | Some(b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+') | Some(b'-')) {
                self.i += 1;
            }
            let exp_start = self.i;
            while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                self.i += 1;
            }
            if self.i == exp_start {
                return None;
            }
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).ok()?;
        s.parse::<f64>().ok().filter(|v| v.is_finite()).map(Json::Num)
    }
}

pub fn parse(s: &str) -> Option<Json> {
    let mut p = Parser::new(s);
    let v = p.parse_value()?;
    p.ws();
    if p.i != p.b.len() {
        return None;
    }
    Some(v)
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_objects_and_escapes() {
        let v = parse(r#"{"target": 32, "theme":"system", "x":[1,2,{"a":true}], "s":"a\"b\u0041"}"#).unwrap();
        let Json::Object(items) = v else { panic!() };
        assert_eq!(items[0], ("target".into(), Json::Num(32.0)));
        assert_eq!(items[3], ("s".into(), Json::Str("a\"bA".into())));
        assert_eq!(parse("{bad"), None);
        assert_eq!(parse("{\"a\":1} trailing"), None);
        assert_eq!(parse("{\"a\":}"), None);
        // 代理对组合 + 非法孤立代理
        assert_eq!(parse(r#""\uD83D\uDE00""#), Some(Json::Str("😀".into())));
        assert_eq!(parse(r#""\uD83D""#), None);
        assert_eq!(parse(r#""\uDE00""#), None);
        // 带 UTF-8 BOM 的配置应正常解析
        assert_eq!(parse("\u{feff}{\"a\":1}"), Some(Json::Object(vec![("a".into(), Json::Num(1.0))])));
        assert_eq!(parse("\u{feff}\"x\""), Some(Json::Str("x".into())));
    }

    #[test]
    fn escapes_strings() {
        assert_eq!(escape("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}