//! Minimal, strict, panic-free RFC 8259 JSON parser and serializer.
//! Zero external dependencies.

use std::fmt;

/// Maximum nesting depth allowed when parsing JSON to prevent stack exhaustion.
pub const MAX_DEPTH: usize = 128;

/// A JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

/// Error returned when parsing invalid JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    pub message: String,
    pub offset: usize,
}

impl JsonError {
    fn new(message: impl Into<String>, offset: usize) -> Self {
        Self {
            message: message.into(),
            offset,
        }
    }
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JSON error at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for JsonError {}

impl JsonValue {
    pub fn object(entries: Vec<(impl Into<String>, JsonValue)>) -> Self {
        JsonValue::Object(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    pub fn string(s: impl Into<String>) -> Self {
        JsonValue::String(s.into())
    }

    pub fn is_null(&self) -> bool {
        matches!(self, JsonValue::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Number(n) if n.is_finite() && n.fract() == 0.0 => {
                if *n >= i64::MIN as f64 && *n < 9223372036854775808.0 {
                    Some(*n as i64)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            JsonValue::Number(n) if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 => {
                if *n < 18446744073709551616.0 {
                    Some(*n as u64)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn as_usize(&self) -> Option<usize> {
        self.as_u64().and_then(|v| usize::try_from(v).ok())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            JsonValue::Object(o) => Some(o.as_slice()),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            JsonValue::Object(entries) => {
                // Return last matching key (matches typical JSON duplicate-key handling).
                entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
            }
            _ => None,
        }
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(JsonValue::as_str)
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(JsonValue::as_bool)
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(JsonValue::as_f64)
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(JsonValue::as_i64)
    }

    pub fn get_u64(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(JsonValue::as_u64)
    }

    pub fn get_usize(&self, key: &str) -> Option<usize> {
        self.get(key).and_then(JsonValue::as_usize)
    }

    pub fn set(&mut self, key: impl Into<String>, value: JsonValue) {
        if let JsonValue::Object(entries) = self {
            let key = key.into();
            if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == &key) {
                *existing = value;
            } else {
                entries.push((key, value));
            }
        }
    }

    pub fn to_json_string(&self) -> String {
        stringify(self)
    }

    pub fn to_pretty_string(&self) -> String {
        stringify_pretty(self)
    }
}

/// Parse a JSON document strictly following RFC 8259.
pub fn parse_json(input: &str) -> Result<JsonValue, JsonError> {
    let mut parser = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    parser.skip_ws();
    if parser.pos >= parser.bytes.len() {
        return Err(JsonError::new("unexpected end of input", parser.pos));
    }
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos < parser.bytes.len() {
        return Err(JsonError::new("trailing characters after JSON value", parser.pos));
    }
    Ok(val)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.bytes.get(self.pos).copied()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        if depth > MAX_DEPTH {
            return Err(JsonError::new("maximum nesting depth exceeded", self.pos));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'n') => {
                self.expect_bytes(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b't') => {
                self.expect_bytes(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.expect_bytes(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'"') => Ok(JsonValue::String(self.parse_string()?)),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(JsonError::new(
                format!("unexpected character '{}'", b as char),
                self.pos,
            )),
            None => Err(JsonError::new("unexpected end of input", self.pos)),
        }
    }

    fn expect_bytes(&mut self, expected: &[u8]) -> Result<(), JsonError> {
        let start = self.pos;
        if self.bytes.len().saturating_sub(self.pos) < expected.len()
            || &self.bytes[self.pos..self.pos + expected.len()] != expected
        {
            return Err(JsonError::new(
                format!("expected '{}'", String::from_utf8_lossy(expected)),
                start,
            ));
        }
        self.pos += expected.len();
        Ok(())
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        if depth > MAX_DEPTH {
            return Err(JsonError::new("maximum nesting depth exceeded", self.pos));
        }
        self.pos += 1; // skip '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let val = self.parse_value(depth)?;
            items.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(b']') {
                        return Err(JsonError::new("trailing comma in array", self.pos));
                    }
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                Some(_) => return Err(JsonError::new("expected ',' or ']' in array", self.pos)),
                None => return Err(JsonError::new("unterminated array", self.pos)),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        if depth > MAX_DEPTH {
            return Err(JsonError::new("maximum nesting depth exceeded", self.pos));
        }
        self.pos += 1; // skip '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(JsonError::new("expected string key in object", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            match self.peek() {
                Some(b':') => self.pos += 1,
                _ => return Err(JsonError::new("expected ':' after object key", self.pos)),
            }
            let val = self.parse_value(depth)?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        return Err(JsonError::new("trailing comma in object", self.pos));
                    }
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(entries));
                }
                Some(_) => return Err(JsonError::new("expected ',' or '}' in object", self.pos)),
                None => return Err(JsonError::new("unterminated object", self.pos)),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        let start = self.pos;
        if self.next() != Some(b'"') {
            return Err(JsonError::new("expected '\"'", start));
        }
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc_pos = self.pos;
                    match self.next() {
                        Some(b'"') => out.push('"'),
                        Some(b'\\') => out.push('\\'),
                        Some(b'/') => out.push('/'),
                        Some(b'b') => out.push('\x08'),
                        Some(b'f') => out.push('\x0c'),
                        Some(b'n') => out.push('\n'),
                        Some(b'r') => out.push('\r'),
                        Some(b't') => out.push('\t'),
                        Some(b'u') => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                // High surrogate: must be followed by \uXXXX low surrogate.
                                let surr_pos = self.pos;
                                if self.next() != Some(b'\\') || self.next() != Some(b'u') {
                                    return Err(JsonError::new(
                                        "missing low surrogate after high surrogate",
                                        surr_pos,
                                    ));
                                }
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(JsonError::new("invalid low surrogate", surr_pos));
                                }
                                let combined = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                match char::from_u32(combined) {
                                    Some(ch) => out.push(ch),
                                    None => {
                                        return Err(JsonError::new(
                                            "invalid unicode scalar value",
                                            surr_pos,
                                        ))
                                    }
                                }
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(JsonError::new("unexpected lone low surrogate", esc_pos));
                            } else {
                                match char::from_u32(code as u32) {
                                    Some(ch) => out.push(ch),
                                    None => {
                                        return Err(JsonError::new(
                                            "invalid unicode code point",
                                            esc_pos,
                                        ))
                                    }
                                }
                            }
                        }
                        Some(_) => return Err(JsonError::new("invalid escape sequence", esc_pos)),
                        None => {
                            return Err(JsonError::new(
                                "unterminated escape sequence",
                                esc_pos,
                            ))
                        }
                    }
                }
                0x00..=0x1F => {
                    return Err(JsonError::new("unescaped control character in string", self.pos));
                }
                0x20..=0x7F => {
                    out.push(b as char);
                    self.pos += 1;
                }
                _ => {
                    // Valid UTF-8 multi-byte sequence because input is &str.
                    let rest = &self.bytes[self.pos..];
                    let s = std::str::from_utf8(rest)
                        .map_err(|_| JsonError::new("invalid UTF-8 in string", self.pos))?;
                    let ch = s
                        .chars()
                        .next()
                        .ok_or_else(|| JsonError::new("unexpected end of string", self.pos))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err(JsonError::new("unterminated string", start))
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        let start = self.pos;
        if self.bytes.len().saturating_sub(self.pos) < 4 {
            return Err(JsonError::new("incomplete \\u escape", start));
        }
        let mut val: u16 = 0;
        for _ in 0..4 {
            let b = self.bytes[self.pos];
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err(JsonError::new("invalid hex digit in \\u escape", self.pos)),
            };
            val = (val << 4) | digit;
            self.pos += 1;
        }
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(JsonError::new("leading zero in number", self.pos));
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(JsonError::new("invalid number", start)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::new("expected digit after decimal point", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::new("expected digit in exponent", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| JsonError::new("invalid number bytes", start))?;
        let n: f64 = slice
            .parse()
            .map_err(|_| JsonError::new("failed to parse number", start))?;
        if !n.is_finite() {
            return Err(JsonError::new("number out of finite f64 range", start));
        }
        Ok(JsonValue::Number(n))
    }
}

/// Serialize a `JsonValue` to compact single-line JSON.
pub fn stringify(value: &JsonValue) -> String {
    let mut out = String::new();
    write_value(value, &mut out, false, 0);
    out
}

/// Serialize a `JsonValue` to human-readable indented JSON.
pub fn stringify_pretty(value: &JsonValue) -> String {
    let mut out = String::new();
    write_value(value, &mut out, true, 0);
    out
}

fn write_value(value: &JsonValue, out: &mut String, pretty: bool, indent: usize) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(true) => out.push_str("true"),
        JsonValue::Bool(false) => out.push_str("false"),
        JsonValue::Number(n) => {
            if !n.is_finite() {
                out.push_str("null");
            } else if *n == 0.0 {
                out.push('0');
            } else if n.fract() == 0.0 && *n >= i64::MIN as f64 && *n < 9223372036854775808.0 {
                use std::fmt::Write;
                let _ = write!(out, "{}", *n as i64);
            } else {
                use std::fmt::Write;
                let _ = write!(out, "{}", n);
            }
        }
        JsonValue::String(s) => write_escaped_string(s, out),
        JsonValue::Array(items) => {
            out.push('[');
            if pretty && !items.is_empty() {
                out.push('\n');
            }
            for (i, item) in items.iter().enumerate() {
                if pretty {
                    push_indent(out, indent + 1);
                }
                write_value(item, out, pretty, indent + 1);
                if i + 1 < items.len() {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                }
            }
            if pretty && !items.is_empty() {
                push_indent(out, indent);
            }
            out.push(']');
        }
        JsonValue::Object(entries) => {
            out.push('{');
            if pretty && !entries.is_empty() {
                out.push('\n');
            }
            for (i, (k, v)) in entries.iter().enumerate() {
                if pretty {
                    push_indent(out, indent + 1);
                }
                write_escaped_string(k, out);
                out.push(':');
                if pretty {
                    out.push(' ');
                }
                write_value(v, out, pretty, indent + 1);
                if i + 1 < entries.len() {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                }
            }
            if pretty && !entries.is_empty() {
                push_indent(out, indent);
            }
            out.push('}');
        }
    }
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
}

fn write_escaped_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_primitives_and_containers() {
        assert_eq!(parse_json("null").unwrap(), JsonValue::Null);
        assert_eq!(parse_json("true").unwrap(), JsonValue::Bool(true));
        assert_eq!(parse_json("false").unwrap(), JsonValue::Bool(false));
        assert_eq!(parse_json("0").unwrap(), JsonValue::Number(0.0));
        assert_eq!(parse_json("-42.5").unwrap(), JsonValue::Number(-42.5));
        assert_eq!(parse_json("1e3").unwrap(), JsonValue::Number(1000.0));
        assert_eq!(parse_json("  [1, \"two\", {}] ").unwrap().as_array().unwrap().len(), 3);
        let obj = parse_json(r#"{"a": 1, "b": [true, null]}"#).unwrap();
        assert_eq!(obj.get_usize("a"), Some(1));
        assert_eq!(obj.get("b").unwrap().as_array().unwrap()[0], JsonValue::Bool(true));
    }

    #[test]
    fn parse_unicode_and_surrogate_pairs() {
        let v = parse_json(r#""\u0041\u00e9\uD83D\uDE00\n\t\"\\\/""#).unwrap();
        assert_eq!(v.as_str(), Some("Aé\u{1F600}\n\t\"\\/"));
        assert!(parse_json(r#""\uD83D""#).is_err());
        assert!(parse_json(r#""\uDE00""#).is_err());
        assert!(parse_json(r#""\uD83D\u0041""#).is_err());
        assert!(parse_json(r#""\u12""#).is_err());
    }

    #[test]
    fn rejects_invalid_json_and_deep_nesting() {
        assert!(parse_json("").is_err());
        assert!(parse_json("01").is_err());
        assert!(parse_json("+1").is_err());
        assert!(parse_json("1.").is_err());
        assert!(parse_json("1e").is_err());
        assert!(parse_json("[1,]").is_err());
        assert!(parse_json(r#"{"a":1,}"#).is_err());
        assert!(parse_json("true false").is_err());
        assert!(parse_json("\"\n\"").is_err());
        assert!(parse_json("NaN").is_err());
        let deep = "[".repeat(MAX_DEPTH + 5) + &"]".repeat(MAX_DEPTH + 5);
        assert!(parse_json(&deep).is_err());
    }

    #[test]
    fn roundtrip_and_escaping() {
        let val = JsonValue::object(vec![
            ("text", JsonValue::string("line1\nline2\t\"quoted\"\\\x01")),
            ("int", JsonValue::Number(200.0)),
            ("neg_zero", JsonValue::Number(-0.0)),
            ("arr", JsonValue::Array(vec![JsonValue::Bool(false), JsonValue::Null])),
        ]);
        let s = stringify(&val);
        assert!(!s.contains('\n'));
        assert!(s.contains(r#"\u0001"#));
        assert!(s.contains(":200"));
        assert!(s.contains(":0"));
        let reparsed = parse_json(&s).unwrap();
        assert_eq!(reparsed.get_str("text"), val.get_str("text"));
        assert_eq!(reparsed.get_i64("int"), Some(200));
        assert_eq!(reparsed.get_f64("neg_zero"), Some(0.0));
        let pretty = stringify_pretty(&val);
        assert!(pretty.contains('\n'));
        assert_eq!(parse_json(&pretty).unwrap().get_str("text"), val.get_str("text"));
    }
}
