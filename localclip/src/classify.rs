//! Pure helpers to tag text (URL / JSON) and to choose reading direction.

use crate::model::{F_JSON, F_URL};

pub fn text_flags(text: &str) -> i64 {
    let t = text.trim();
    let mut f = 0;
    if is_url(t) {
        f |= F_URL;
    } else if is_json(t) {
        f |= F_JSON;
    }
    f
}

pub fn is_url(t: &str) -> bool {
    if t.is_empty() || t.len() > 4096 || t.contains(char::is_whitespace) {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else if let Some(r) = lower.strip_prefix("www.") {
        r
    } else if lower.starts_with("mailto:") || lower.starts_with("ftp://") {
        return true;
    } else {
        return false;
    };
    rest.contains('.') || rest.starts_with("localhost")
}

/// Minimal JSON validator (objects/arrays only), bounded in size.
pub fn is_json(t: &str) -> bool {
    if t.len() < 2 || t.len() > 2_000_000 {
        return false;
    }
    let b = t.as_bytes();
    if !matches!(b[0], b'{' | b'[') {
        return false;
    }
    let mut p = Parser { b, i: 0, depth: 0 };
    p.ws();
    if !p.value() {
        return false;
    }
    p.ws();
    p.i == b.len()
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: u32,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn lit(&mut self, s: &[u8]) -> bool {
        if self.b[self.i..].starts_with(s) {
            self.i += s.len();
            true
        } else {
            false
        }
    }
    fn value(&mut self) -> bool {
        self.ws();
        match self.peek() {
            Some(b'{') => self.container(b'}', true),
            Some(b'[') => self.container(b']', false),
            Some(b'"') => self.string(),
            Some(b't') => self.lit(b"true"),
            Some(b'f') => self.lit(b"false"),
            Some(b'n') => self.lit(b"null"),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            _ => false,
        }
    }
    fn container(&mut self, close: u8, object: bool) -> bool {
        self.depth += 1;
        if self.depth > 256 {
            return false;
        }
        self.i += 1;
        self.ws();
        if self.peek() == Some(close) {
            self.i += 1;
            self.depth -= 1;
            return true;
        }
        loop {
            if object {
                self.ws();
                if !self.string() {
                    return false;
                }
                self.ws();
                if self.peek() != Some(b':') {
                    return false;
                }
                self.i += 1;
            }
            if !self.value() {
                return false;
            }
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(c) if c == close => {
                    self.i += 1;
                    self.depth -= 1;
                    return true;
                }
                _ => return false,
            }
        }
    }
    fn string(&mut self) -> bool {
        if self.peek() != Some(b'"') {
            return false;
        }
        self.i += 1;
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                b'"' => return true,
                b'\\' => self.i += 1,
                c if c < 0x20 => return false,
                _ => {}
            }
        }
        false
    }
    fn number(&mut self) -> bool {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                self.i += 1;
            } else {
                break;
            }
        }
        self.i > start
    }
}

/// True if the first strong directional character is Hebrew/Arabic.
pub fn is_rtl(text: &str) -> bool {
    for c in text.chars() {
        let u = c as u32;
        if (0x0590..=0x08FF).contains(&u) || (0xFB1D..=0xFDFF).contains(&u) || (0xFE70..=0xFEFF).contains(&u) {
            return true;
        }
        if c.is_alphabetic() {
            return false;
        }
    }
    false
}

/// Pretty-prints JSON that already passed `is_json` (for the details view).
pub fn pretty_json(t: &str) -> String {
    let mut out = String::with_capacity(t.len() + t.len() / 4);
    let mut indent = 0usize;
    let mut in_str = false;
    let mut esc = false;
    let nl = |out: &mut String, n: usize| {
        out.push_str("\r\n");
        for _ in 0..n {
            out.push_str("  ");
        }
    };
    let chars: Vec<char> = t.trim().chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else {
            match c {
                '"' => {
                    in_str = true;
                    out.push(c);
                }
                '{' | '[' => {
                    let close = if c == '{' { '}' } else { ']' };
                    let mut j = i + 1;
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if j < chars.len() && chars[j] == close {
                        out.push(c);
                        out.push(close);
                        i = j;
                    } else {
                        indent += 1;
                        out.push(c);
                        nl(&mut out, indent);
                    }
                }
                '}' | ']' => {
                    indent = indent.saturating_sub(1);
                    nl(&mut out, indent);
                    out.push(c);
                }
                ',' => {
                    out.push(c);
                    nl(&mut out, indent);
                }
                ':' => out.push_str(": "),
                c if c.is_whitespace() => {}
                _ => out.push(c),
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(is_url("https://example.com/a?b=1"));
        assert!(is_url("www.ynet.co.il"));
        assert!(!is_url("https://exa mple.com"));
        assert!(!is_url("hello"));
    }

    #[test]
    fn json() {
        assert!(is_json(r#"{"a": [1, 2.5e3, true, null], "b": {"c": "ש\"x"}}"#));
        assert!(is_json("[]"));
        assert!(!is_json("{a:1}"));
        assert!(!is_json("[1,2"));
        assert!(!is_json("plain"));
        assert_eq!(text_flags(" {\"x\":1} "), F_JSON);
    }

    #[test]
    fn rtl() {
        assert!(is_rtl("  123 שלום world"));
        assert!(!is_rtl("hello שלום"));
    }

    #[test]
    fn pretty() {
        let p = pretty_json(r#"{"a":[1,2],"b":{}}"#);
        assert!(p.contains("\"a\": ["));
        assert!(p.contains("\"b\": {}"));
    }
}
