//! Dependency-free JSON parser used by the shared scenario schema.
//!
//! The headless CLI and the desktop app both include this file through
//! `#[path]`, so scenario JSON parsing has a single implementation without
//! requiring extra Cargo dependencies in `apps/desktop`. It supports the JSON
//! subset needed by scenario files (integers, strings, booleans, arrays and
//! objects); floating-point numbers are recognized syntactically and rejected
//! by the typed integer extractors, matching the generator's `deny_unknown_fields`
//! integer-only schema.

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Int(i128),
    Float,
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Int(_) => "integer",
            Self::Float => "floating-point number",
            Self::String(_) => "string",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        }
    }

    pub(crate) fn into_object(self, context: &str) -> Result<Vec<(String, JsonValue)>, String> {
        match self {
            Self::Object(entries) => Ok(entries),
            other => Err(format!(
                "invalid type for {context}: expected object, found {}",
                other.kind()
            )),
        }
    }

    pub(crate) fn into_array(self, field: &str) -> Result<Vec<JsonValue>, String> {
        match self {
            Self::Array(values) => Ok(values),
            other => Err(format!(
                "invalid type for `{field}`: expected array, found {}",
                other.kind()
            )),
        }
    }

    pub(crate) fn into_string(self, field: &str) -> Result<String, String> {
        match self {
            Self::String(value) => Ok(value),
            other => Err(format!(
                "invalid type for `{field}`: expected string, found {}",
                other.kind()
            )),
        }
    }

    pub(crate) fn into_bool(self, field: &str) -> Result<bool, String> {
        match self {
            Self::Bool(value) => Ok(value),
            other => Err(format!(
                "invalid type for `{field}`: expected boolean, found {}",
                other.kind()
            )),
        }
    }

    fn into_signed(self, field: &str) -> Result<i128, String> {
        match self {
            Self::Int(value) => Ok(value),
            other => Err(format!(
                "invalid type for `{field}`: expected integer, found {}",
                other.kind()
            )),
        }
    }

    pub(crate) fn into_i64(self, field: &str) -> Result<i64, String> {
        let value = self.into_signed(field)?;
        i64::try_from(value)
            .map_err(|_| format!("invalid value for `{field}`: integer out of range"))
    }

    pub(crate) fn into_u64(self, field: &str) -> Result<u64, String> {
        let value = self.into_signed(field)?;
        u64::try_from(value)
            .map_err(|_| format!("invalid value for `{field}`: expected unsigned integer"))
    }

    pub(crate) fn into_i32(self, field: &str) -> Result<i32, String> {
        let value = self.into_signed(field)?;
        i32::try_from(value)
            .map_err(|_| format!("invalid value for `{field}`: expected signed 32-bit integer"))
    }

    pub(crate) fn into_u32(self, field: &str) -> Result<u32, String> {
        let value = self.into_signed(field)?;
        u32::try_from(value)
            .map_err(|_| format!("invalid value for `{field}`: expected unsigned 32-bit integer"))
    }
}

pub(crate) fn parse_json(source: &str) -> Result<JsonValue, String> {
    let mut parser = Parser {
        chars: source.chars().collect(),
        pos: 0,
    };
    parser.skip_whitespace();
    let value = parser.parse_value()?;
    parser.skip_whitespace();
    if parser.pos != parser.chars.len() {
        return Err(parser.error("trailing characters after JSON value"));
    }
    Ok(value)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn error(&self, message: impl AsRef<str>) -> String {
        format!("{} at character {}", message.as_ref(), self.pos)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let value = self.peek()?;
        self.pos += 1;
        Some(value)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn expect_char(&mut self, expected: char) -> Result<(), String> {
        match self.bump() {
            Some(value) if value == expected => Ok(()),
            _ => Err(self.error(format!("expected `{expected}`"))),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_whitespace();
        match self.peek() {
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some('"') => self.parse_string().map(JsonValue::String),
            Some('t') => self.parse_literal("true", JsonValue::Bool(true)),
            Some('f') => self.parse_literal("false", JsonValue::Bool(false)),
            Some('n') => self.parse_literal("null", JsonValue::Null),
            Some('-' | '0'..='9') => self.parse_number(),
            Some(other) => Err(self.error(format!("unexpected character `{other}`"))),
            None => Err(self.error("unexpected end of input")),
        }
    }

    fn parse_literal(&mut self, literal: &str, value: JsonValue) -> Result<JsonValue, String> {
        for expected in literal.chars() {
            if self.bump() != Some(expected) {
                return Err(self.error(format!("invalid literal, expected `{literal}`")));
            }
        }
        Ok(value)
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.expect_char('{')?;
        self.skip_whitespace();
        let mut entries = Vec::new();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_whitespace();
            if self.peek() != Some('"') {
                return Err(self.error("expected string object key"));
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            self.expect_char(':')?;
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_whitespace();
            match self.bump() {
                Some(',') => continue,
                Some('}') => return Ok(JsonValue::Object(entries)),
                _ => return Err(self.error("expected `,` or `}` in object")),
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.expect_char('[')?;
        self.skip_whitespace();
        let mut values = Vec::new();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(JsonValue::Array(values));
        }
        loop {
            values.push(self.parse_value()?);
            self.skip_whitespace();
            match self.bump() {
                Some(',') => continue,
                Some(']') => return Ok(JsonValue::Array(values)),
                _ => return Err(self.error("expected `,` or `]` in array")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_char('"')?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated string"));
            };
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escape) = self.bump() else {
                        return Err(self.error("unterminated escape"));
                    };
                    match escape {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let first = self.parse_hex_quad()?;
                            let code = if (0xD800..=0xDBFF).contains(&first) {
                                self.expect_char('\\')?;
                                self.expect_char('u')?;
                                let second = self.parse_hex_quad()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(self.error("invalid low surrogate"));
                                }
                                0x10000
                                    + ((u32::from(first) - 0xD800) << 10)
                                    + (u32::from(second) - 0xDC00)
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(self.error("unpaired low surrogate"));
                            } else {
                                u32::from(first)
                            };
                            let Some(decoded) = char::from_u32(code) else {
                                return Err(self.error("invalid unicode escape"));
                            };
                            out.push(decoded);
                        }
                        other => return Err(self.error(format!("invalid escape `\\{other}`"))),
                    }
                }
                ch if ch < '\u{0020}' => {
                    return Err(self.error("unescaped control character in string"));
                }
                other => out.push(other),
            }
        }
    }

    fn parse_hex_quad(&mut self) -> Result<u16, String> {
        let mut value = 0u16;
        for _ in 0..4 {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated unicode escape"));
            };
            let digit = ch
                .to_digit(16)
                .ok_or_else(|| self.error("invalid unicode escape digit"))?;
            value = (value << 4) | digit as u16;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
            if !matches!(self.peek(), Some('0'..='9')) {
                return Err(self.error("invalid number: expected digit after `-`"));
            }
        }
        match self.peek() {
            Some('0') => {
                self.pos += 1;
                if matches!(self.peek(), Some('0'..='9')) {
                    return Err(self.error("invalid number: leading zero"));
                }
            }
            Some('1'..='9') => {
                while matches!(self.peek(), Some('0'..='9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error("invalid number")),
        }
        let mut is_float = false;
        if self.peek() == Some('.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some('0'..='9')) {
                return Err(self.error("invalid number: expected digit after `.`"));
            }
            while matches!(self.peek(), Some('0'..='9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some('0'..='9')) {
                return Err(self.error("invalid number: expected exponent digit"));
            }
            while matches!(self.peek(), Some('0'..='9')) {
                self.pos += 1;
            }
        }
        if is_float {
            return Ok(JsonValue::Float);
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let value = text
            .parse::<i128>()
            .map_err(|_| self.error("invalid number: integer out of range"))?;
        Ok(JsonValue::Int(value))
    }
}
