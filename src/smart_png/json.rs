//! Bounded JSON grammar shared by Smart PNG and review document persistence.
use super::{
    MAX_JSON_DEPTH, MAX_JSON_NODES, MAX_STATE_DECOMPRESSED_BYTES, MAX_TOTAL_TEXT_MEMORY,
    SmartPngError,
};
use std::collections::BTreeMap;

pub(super) fn format_json_f32(v: f32) -> String {
    if !v.is_finite() {
        "0.0".to_owned()
    } else if v.fract() == 0.0 {
        format!("{:.1}", v)
    } else {
        format!("{v}")
    }
}

pub(crate) fn push_json_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0C' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(super) fn push_json_kv_str(out: &mut String, key: &str, val: &str, is_first: bool) {
    if !is_first {
        out.push(',');
    }
    push_json_escaped_str(out, key);
    out.push(':');
    push_json_escaped_str(out, val);
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub(super) fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        if let Self::Object(m) = self { Some(m) } else { None }
    }

    pub(super) fn as_array(&self) -> Option<&[JsonValue]> {
        if let Self::Array(a) = self { Some(a) } else { None }
    }

    pub(super) fn as_str(&self) -> Option<&str> {
        if let Self::String(s) = self { Some(s) } else { None }
    }

    pub(super) fn as_bool(&self) -> Option<bool> {
        if let Self::Bool(b) = self { Some(*b) } else { None }
    }

    pub(super) fn as_f32(&self) -> Option<f32> {
        if let Self::Number(n) = self { Some(*n as f32) } else { None }
    }

    pub(super) fn as_u64(&self) -> Option<u64> {
        if let Self::Number(n) = self {
            if *n >= 0.0 && n.is_finite() { Some(n.round() as u64) } else { None }
        } else {
            None
        }
    }
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
    nodes: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, bytes: src.as_bytes(), pos: 0, depth: 0, nodes: 0 }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonValue, SmartPngError> {
        if self.depth >= MAX_JSON_DEPTH || self.nodes >= MAX_JSON_NODES {
            return Err(SmartPngError::ImportLimitExceeded("JSON depth or node count".to_owned()));
        }
        self.depth += 1;
        self.nodes += 1;
        let value = self.parse_value_inner();
        self.depth -= 1;
        value
    }

    fn parse_value_inner(&mut self) -> Result<JsonValue, SmartPngError> {
        let Some(b) = self.peek() else {
            return Err(SmartPngError::InvalidJson("Unexpected end of JSON input".to_owned()));
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => {
                if self.bytes[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Ok(JsonValue::Bool(true))
                } else {
                    Err(SmartPngError::InvalidJson("Invalid literal starting with 't'".to_owned()))
                }
            }
            b'f' => {
                if self.bytes[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Ok(JsonValue::Bool(false))
                } else {
                    Err(SmartPngError::InvalidJson("Invalid literal starting with 'f'".to_owned()))
                }
            }
            b'n' => {
                if self.bytes[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Ok(JsonValue::Null)
                } else {
                    Err(SmartPngError::InvalidJson("Invalid literal starting with 'n'".to_owned()))
                }
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(SmartPngError::InvalidJson(format!(
                "Unexpected character '{}' at byte {}",
                other as char, self.pos
            ))),
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, SmartPngError> {
        self.pos += 1; // consume '{'
        let mut map = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(SmartPngError::InvalidJson(
                    "Expected string key in JSON object".to_owned(),
                ));
            }
            let key = self.parse_string()?;
            if self.peek() != Some(b':') {
                return Err(SmartPngError::InvalidJson(
                    "Expected ':' after key in JSON object".to_owned(),
                ));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);

            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => {
                    return Err(SmartPngError::InvalidJson(
                        "Expected ',' or '}' in JSON object".to_owned(),
                    ));
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, SmartPngError> {
        self.pos += 1; // consume '['
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let val = self.parse_value()?;
            items.push(val);
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    return Err(SmartPngError::InvalidJson(
                        "Expected ',' or ']' in JSON array".to_owned(),
                    ));
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, SmartPngError> {
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(SmartPngError::InvalidJson("Expected '\"'".to_owned()));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.bytes.len() {
                    return Err(SmartPngError::InvalidJson(
                        "Unterminated escape sequence in JSON string".to_owned(),
                    ));
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0C'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if self.pos + 4 > self.bytes.len() {
                            return Err(SmartPngError::InvalidJson(
                                "Truncated \\uXXXX escape in JSON string".to_owned(),
                            ));
                        }
                        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                            .map_err(|e| SmartPngError::InvalidJson(e.to_string()))?;
                        let code = u16::from_str_radix(hex, 16)
                            .map_err(|e| SmartPngError::InvalidJson(e.to_string()))?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        } else {
                            return Err(SmartPngError::InvalidJson(
                                "Invalid Unicode scalar in \\uXXXX escape".to_owned(),
                            ));
                        }
                    }
                    other => {
                        return Err(SmartPngError::InvalidJson(format!(
                            "Unsupported JSON escape '\\{}'",
                            other as char
                        )));
                    }
                }
            } else {
                if b < 0x20 {
                    return Err(SmartPngError::InvalidJson(
                        "Unescaped JSON control character".to_owned(),
                    ));
                }
                // src is already UTF-8; positions advance only at character boundaries.
                let tail = &self.src[self.pos..];
                let ch = tail.chars().next().ok_or_else(|| {
                    SmartPngError::InvalidJson("Unexpected EOF in JSON string".to_owned())
                })?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(SmartPngError::InvalidJson("Unterminated JSON string".to_owned()))
    }

    fn parse_number(&mut self) -> Result<JsonValue, SmartPngError> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let num_str = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|e| SmartPngError::InvalidJson(e.to_string()))?;
        let val = num_str
            .parse::<f64>()
            .map_err(|e| SmartPngError::InvalidJson(format!("Invalid number '{num_str}': {e}")))?;
        if !val.is_finite() {
            return Err(SmartPngError::InvalidJson("Non-finite number in JSON".to_owned()));
        }
        Ok(JsonValue::Number(val))
    }
}

pub(crate) fn parse_json_value(src: &str) -> Result<JsonValue, SmartPngError> {
    parse_json_value_with_limit(src, MAX_STATE_DECOMPRESSED_BYTES)
}

/// Catalog callers use a separate byte budget while retaining the shared depth/node limits.
pub(crate) fn parse_json_value_with_limit(
    src: &str,
    max_bytes: usize,
) -> Result<JsonValue, SmartPngError> {
    if src.len() > max_bytes.min(MAX_TOTAL_TEXT_MEMORY) {
        return Err(SmartPngError::ImportLimitExceeded("JSON input bytes".to_owned()));
    }
    let mut parser = JsonParser::new(src);
    let val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(SmartPngError::InvalidJson(
            "Trailing non-whitespace characters after JSON root value".to_owned(),
        ));
    }
    Ok(val)
}
