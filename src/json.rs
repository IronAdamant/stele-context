//! JSON parser and writer. Object keys keep insertion order.

pub use crate::json_py::py_repr;
use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn object(pairs: Vec<(&str, Value)>) -> Value {
        Value::Object(
            pairs
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
    }

    pub fn string(text: impl Into<String>) -> Value {
        Value::String(text.into())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub offset: usize,
}

/// Maximum JSON nesting depth allowed during parsing (prevents stack overflow).
pub const MAX_JSON_DEPTH: usize = 128;

pub fn parse(input: &str) -> Result<Value, ParseError> {
    let mut parser = Parser {
        text: input,
        bytes: input.as_bytes(),
        index: 0,
        depth: 0,
    };
    parser.skip();
    let value = parser.value()?;
    parser.skip();
    if parser.index != parser.bytes.len() {
        return Err(parser.error("trailing input"));
    }
    Ok(value)
}

/// `json.dumps` default separators and ASCII escapes, for zlib KV files.
pub fn dumps_python(value: &Value) -> String {
    let mut out = String::new();
    write_python(&mut out, value);
    out
}

fn write_python(out: &mut String, value: &Value) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_python(out, item);
            }
            out.push(']');
        }
        Value::Object(pairs) => {
            out.push('{');
            for (index, (key, item)) in pairs.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_string(out, key);
                out.push_str(": ");
                write_python(out, item);
            }
            out.push('}');
        }
        other => write_value(out, other),
    }
}

pub fn to_string(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

pub fn to_vec(value: &Value) -> Vec<u8> {
    to_string(value).into_bytes()
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    index: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> ParseError {
        ParseError {
            message: message.to_string(),
            offset: self.index,
        }
    }

    fn skip(&mut self) {
        while let Some(byte) = self.bytes.get(self.index) {
            if byte.is_ascii_whitespace() {
                self.index += 1;
            } else {
                break;
            }
        }
    }

    fn value(&mut self) -> Result<Value, ParseError> {
        self.skip();
        match self.bytes.get(self.index).copied() {
            Some(b'n') => self.literal(b"null", Value::Null),
            Some(b't') => self.literal(b"true", Value::Bool(true)),
            Some(b'f') => self.literal(b"false", Value::Bool(false)),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'[') => self.array(),
            Some(b'{') => self.object(),
            Some(b'-') | Some(b'0'..=b'9') => self.number(),
            _ => Err(self.error("expected a JSON value")),
        }
    }

    fn literal(&mut self, text: &[u8], value: Value) -> Result<Value, ParseError> {
        if self.bytes[self.index..].starts_with(text) {
            self.index += text.len();
            Ok(value)
        } else {
            Err(self.error("invalid literal"))
        }
    }

    fn array(&mut self) -> Result<Value, ParseError> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(self.error("maximum JSON nesting depth exceeded"));
        }
        self.depth += 1;
        let result = self.array_body();
        self.depth -= 1;
        result
    }

    fn array_body(&mut self) -> Result<Value, ParseError> {
        self.index += 1;
        let mut items = Vec::new();
        self.skip();
        if self.bytes.get(self.index) == Some(&b']') {
            self.index += 1;
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.skip();
            match self.bytes.get(self.index) {
                Some(b',') => {
                    self.index += 1;
                    self.skip();
                }
                Some(b']') => {
                    self.index += 1;
                    break;
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
        Ok(Value::Array(items))
    }

    fn object(&mut self) -> Result<Value, ParseError> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(self.error("maximum JSON nesting depth exceeded"));
        }
        self.depth += 1;
        let result = self.object_body();
        self.depth -= 1;
        result
    }

    fn object_body(&mut self) -> Result<Value, ParseError> {
        self.index += 1;
        let mut pairs = Vec::new();
        self.skip();
        if self.bytes.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Ok(Value::Object(pairs));
        }
        loop {
            self.skip();
            if self.bytes.get(self.index) != Some(&b'"') {
                return Err(self.error("expected a string key"));
            }
            let key = self.string()?;
            self.skip();
            if self.bytes.get(self.index) != Some(&b':') {
                return Err(self.error("expected ':'"));
            }
            self.index += 1;
            let value = self.value()?;
            if let Some(existing) = pairs.iter_mut().find(|(name, _)| name == &key) {
                existing.1 = value;
            } else {
                pairs.push((key, value));
            }
            self.skip();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    break;
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
        Ok(Value::Object(pairs))
    }

    /// Runs between escapes are copied as `str` slices of the input: they
    /// start and end at ASCII bytes, so they are whole characters and need
    /// no second UTF-8 check, and a string without escapes is one exact
    /// allocation (2.7).
    fn string(&mut self) -> Result<String, ParseError> {
        self.index += 1;
        let mut out = String::new();
        loop {
            let rest = &self.bytes[self.index..];
            let special = rest
                .iter()
                .position(|byte| *byte == b'"' || *byte == b'\\' || *byte < 0x20);
            let Some(special) = special else {
                return Err(self.error("unterminated string"));
            };
            let run = &self.text[self.index..self.index + special];
            self.index += special;
            match self.bytes[self.index] {
                b'"' => {
                    self.index += 1;
                    // Every escape pushes at least one byte: empty means
                    // there was none.
                    if out.is_empty() {
                        return Ok(run.to_string());
                    }
                    out.push_str(run);
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(run);
                    self.index += 1;
                    let esc = self
                        .bytes
                        .get(self.index)
                        .copied()
                        .ok_or_else(|| self.error("truncated escape"))?;
                    self.index += 1;
                    match esc {
                        b'"' | b'\\' | b'/' => out.push(esc as char),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.unicode_escape()?),
                        _ => return Err(self.error("invalid escape")),
                    }
                }
                _ => return Err(self.error("unescaped control character")),
            }
        }
    }

    fn read_hex4(&mut self) -> Result<u16, ParseError> {
        if self.index + 4 > self.bytes.len() {
            return Err(self.error("truncated unicode escape"));
        }
        let hex = std::str::from_utf8(&self.bytes[self.index..self.index + 4])
            .map_err(|_| self.error("invalid unicode escape"))?;
        self.index += 4;
        u16::from_str_radix(hex, 16).map_err(|_| self.error("invalid unicode escape"))
    }

    fn unicode_escape(&mut self) -> Result<char, ParseError> {
        let code = self.read_hex4()?;
        if (0xD800..=0xDBFF).contains(&code) {
            if self.bytes.get(self.index..self.index + 2) != Some(b"\\u") {
                return Err(self.error("lone high surrogate"));
            }
            self.index += 2;
            let low = self.read_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(self.error("invalid low surrogate"));
            }
            let combined = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
            return char::from_u32(combined).ok_or_else(|| self.error("invalid unicode scalar"));
        }
        if (0xDC00..=0xDFFF).contains(&code) {
            return Err(self.error("lone low surrogate"));
        }
        char::from_u32(code as u32).ok_or_else(|| self.error("invalid unicode scalar"))
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.index;
        if self.bytes.get(self.index) == Some(&b'-') {
            self.index += 1;
        }
        match self.bytes.get(self.index) {
            Some(b'0') => self.index += 1,
            Some(b'1'..=b'9') => {
                self.index += 1;
                while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                    self.index += 1;
                }
            }
            _ => return Err(self.error("invalid number")),
        }
        let mut fractional = false;
        if self.bytes.get(self.index) == Some(&b'.') {
            fractional = true;
            self.index += 1;
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err(self.error("invalid fraction"));
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        if matches!(self.bytes.get(self.index), Some(b'e' | b'E')) {
            fractional = true;
            self.index += 1;
            if matches!(self.bytes.get(self.index), Some(b'+' | b'-')) {
                self.index += 1;
            }
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err(self.error("invalid exponent"));
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        let lexeme = std::str::from_utf8(&self.bytes[start..self.index])
            .map_err(|_| self.error("invalid number"))?;
        if !fractional {
            if let Ok(integer) = lexeme.parse::<i64>() {
                return Ok(Value::Int(integer));
            }
        }
        let float = lexeme
            .parse::<f64>()
            .map_err(|_| self.error("invalid number"))?;
        if !float.is_finite() {
            return Err(self.error("non-finite number"));
        }
        Ok(Value::Float(float))
    }
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(integer) => {
            let _ = write!(out, "{integer}");
        }
        Value::Float(float) => {
            if !float.is_finite() {
                out.push_str("null");
            } else {
                let text = format!("{float}");
                out.push_str(&text);
                if !text.contains('.') && !text.contains('e') && !text.contains('E') {
                    out.push_str(".0");
                }
            }
        }
        Value::String(text) => write_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(pairs) => {
            out.push('{');
            for (index, (key, item)) in pairs.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{code:04x}", code = ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_key_order() {
        let raw = r#"{"b":1,"a":[true,null,"x"],"b":2}"#;
        let value = parse(raw).unwrap();
        assert_eq!(to_string(&value), r#"{"b":2,"a":[true,null,"x"]}"#);
    }

    #[test]
    fn rejects_trailing_comma_and_junk() {
        assert!(parse("[1,]").is_err());
        assert!(parse("1 2").is_err());
        assert!(parse("\"unterminated").is_err());
    }

    #[test]
    fn string_escapes() {
        let value = parse(r#""a\"b\n\u0041""#).unwrap();
        assert_eq!(value, Value::String("a\"b\nA".to_string()));
    }

    /// 2.7: runs between escapes are copied as `str` slices; multibyte
    /// characters next to escapes and at either end stay whole.
    #[test]
    fn multibyte_runs_around_escapes() {
        let value = parse(r#"["héllo", "é\tβ\u00e9ß", "\u4e2d文", "", "\n"]"#).unwrap();
        let want = ["héllo", "é\tβéß", "中文", "", "\n"];
        assert_eq!(
            value,
            Value::Array(want.iter().map(|text| Value::string(*text)).collect())
        );
        assert!(parse(r#""\u00""#).is_err());
        assert!(parse(r#""\u00é0""#).is_err());
    }
    #[test]
    fn surrogate_pairs_decode_and_lone_surrogates_fail() {
        assert_eq!(
            parse(r#""\uD83E\uDD80.rs""#).unwrap(),
            Value::String("🦀.rs".to_string())
        );
        assert!(parse(r#""\uD83E""#).is_err());
        assert!(parse(r#""\uDD80""#).is_err());
        assert!(parse(r#""\uD83E\u0041""#).is_err());
    }
}
