use std::fmt::Write as _;

/// Minimal zero-dependency RFC 8259 JSON serializer.
pub struct Json {
    buf: String,
    first: Vec<bool>,
    expecting_value: bool,
}

impl Json {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: String::with_capacity(cap),
            first: Vec::with_capacity(8),
            expecting_value: false,
        }
    }

    pub fn finish(self) -> String {
        self.buf
    }

    fn comma(&mut self) {
        if self.expecting_value {
            self.expecting_value = false;
            return;
        }
        if let Some(is_first) = self.first.last_mut() {
            if *is_first {
                *is_first = false;
            } else {
                self.buf.push(',');
            }
        }
    }

    pub fn obj_begin(&mut self) {
        self.comma();
        self.buf.push('{');
        self.first.push(true);
    }

    pub fn obj_end(&mut self) {
        self.first.pop();
        self.buf.push('}');
    }

    pub fn arr_begin(&mut self) {
        self.comma();
        self.buf.push('[');
        self.first.push(true);
    }

    pub fn arr_end(&mut self) {
        self.first.pop();
        self.buf.push(']');
    }

    pub fn key(&mut self, k: &str) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        self.expecting_value = true;
    }

    fn val_prefix(&mut self) {
        self.comma();
    }

    pub fn str_val(&mut self, s: &str) {
        self.val_prefix();
        self.push_escaped(s);
    }

    pub fn u64_val(&mut self, v: u64) {
        self.val_prefix();
        let _ = write!(self.buf, "{v}");
    }

    pub fn i64_val(&mut self, v: i64) {
        self.val_prefix();
        let _ = write!(self.buf, "{v}");
    }

    pub fn f64_val(&mut self, v: f64) {
        self.val_prefix();
        if v.is_finite() {
            let rounded = (v * 10.0).round() / 10.0;
            let _ = write!(self.buf, "{rounded:.1}");
        } else {
            self.buf.push_str("0.0");
        }
    }

    pub fn f64_2_val(&mut self, v: f64) {
        self.val_prefix();
        if v.is_finite() {
            let rounded = (v * 100.0).round() / 100.0;
            let _ = write!(self.buf, "{rounded:.2}");
        } else {
            self.buf.push_str("0.00");
        }
    }

    pub fn bool_val(&mut self, v: bool) {
        self.val_prefix();
        self.buf.push_str(if v { "true" } else { "false" });
    }

    pub fn null_val(&mut self) {
        self.val_prefix();
        self.buf.push_str("null");
    }

    pub fn field_str(&mut self, k: &str, v: &str) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        self.push_escaped(v);
    }

    pub fn field_opt_str(&mut self, k: &str, v: Option<&str>) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        match v {
            Some(s) => self.push_escaped(s),
            None => self.buf.push_str("null"),
        }
    }

    pub fn field_u64(&mut self, k: &str, v: u64) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        let _ = write!(self.buf, "{v}");
    }

    pub fn field_opt_u64(&mut self, k: &str, v: Option<u64>) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        match v {
            Some(n) => {
                let _ = write!(self.buf, "{n}");
            }
            None => self.buf.push_str("null"),
        }
    }

    pub fn field_f64(&mut self, k: &str, v: f64) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        if v.is_finite() {
            let rounded = (v * 10.0).round() / 10.0;
            let _ = write!(self.buf, "{rounded:.1}");
        } else {
            self.buf.push_str("0.0");
        }
    }

    pub fn field_f64_2(&mut self, k: &str, v: f64) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        if v.is_finite() {
            let rounded = (v * 100.0).round() / 100.0;
            let _ = write!(self.buf, "{rounded:.2}");
        } else {
            self.buf.push_str("0.00");
        }
    }

    pub fn field_bool(&mut self, k: &str, v: bool) {
        self.comma();
        self.push_escaped(k);
        self.buf.push(':');
        self.buf.push_str(if v { "true" } else { "false" });
    }

    /// Starts an object value for a key cleanly without extra sentinel imbalance.
    pub fn field_obj_begin(&mut self, k: &str) {
        self.comma();
        self.push_escaped(k);
        self.buf.push_str(":{");
        self.first.push(true);
    }

    /// Starts an array value for a key cleanly without extra sentinel imbalance.
    pub fn field_arr_begin(&mut self, k: &str) {
        self.comma();
        self.push_escaped(k);
        self.buf.push_str(":[");
        self.first.push(true);
    }

    fn push_escaped(&mut self, s: &str) {
        self.buf.push('"');
        for ch in s.chars() {
            match ch {
                '"' => self.buf.push_str("\\\""),
                '\\' => self.buf.push_str("\\\\"),
                '\n' => self.buf.push_str("\\n"),
                '\r' => self.buf.push_str("\\r"),
                '\t' => self.buf.push_str("\\t"),
                '\x08' => self.buf.push_str("\\b"),
                '\x0c' => self.buf.push_str("\\f"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(self.buf, "\\u{:04x}", c as u32);
                }
                c => self.buf.push(c),
            }
        }
        self.buf.push('"');
    }
}

/// A parsed JSON value. Object keys keep their order.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    /// Non-negative whole numbers only.
    pub fn as_u64(&self) -> Option<u64> {
        self.as_f64()
            .filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n <= 9.0e15)
            .map(|n| n as u64)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

const MAX_DEPTH: u32 = 32;

/// Parses one complete JSON document; `None` on any syntax error.
pub fn parse(text: &str) -> Option<Value> {
    let mut parser = Parser {
        chars: text.chars().peekable(),
    };
    let value = parser.value(0)?;
    parser.space();
    parser.chars.next().is_none().then_some(value)
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.chars.next_if(|c| c.is_ascii_whitespace()).is_some() {}
    }

    fn value(&mut self, depth: u32) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match *self.chars.peek()? {
            '"' => self.string().map(Value::Str),
            '{' => {
                self.chars.next();
                let mut fields: Vec<(String, Value)> = Vec::new();
                self.space();
                if self.chars.next_if_eq(&'}').is_some() {
                    return Some(Value::Obj(fields));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.space();
                    self.chars.next_if_eq(&':')?;
                    fields.push((key, self.value(depth + 1)?));
                    self.space();
                    match self.chars.next()? {
                        ',' => {}
                        '}' => return Some(Value::Obj(fields)),
                        _ => return None,
                    }
                }
            }
            '[' => {
                self.chars.next();
                let mut items = Vec::new();
                self.space();
                if self.chars.next_if_eq(&']').is_some() {
                    return Some(Value::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    match self.chars.next()? {
                        ',' => {}
                        ']' => return Some(Value::Arr(items)),
                        _ => return None,
                    }
                }
            }
            _ => {
                let mut word = String::new();
                while let Some(c) = self
                    .chars
                    .next_if(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                {
                    word.push(c);
                }
                match word.as_str() {
                    "true" => Some(Value::Bool(true)),
                    "false" => Some(Value::Bool(false)),
                    "null" => Some(Value::Null),
                    n => n.parse().ok().map(Value::Num),
                }
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.chars.next_if_eq(&'"')?;
        let mut out = String::new();
        loop {
            match self.chars.next()? {
                '"' => return Some(out),
                '\\' => match self.chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\x08'),
                    'f' => out.push('\x0c'),
                    'u' => {
                        let hex: String = (0..4).filter_map(|_| self.chars.next()).collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code).unwrap_or('?'));
                    }
                    c @ ('"' | '\\' | '/') => out.push(c),
                    _ => return None,
                },
                c => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Json;

    #[test]
    fn encodes_nested_json_and_escapes() {
        let mut j = Json::with_capacity(128);
        j.obj_begin();
        j.field_str("msg", "hi \"ncue\"\nline2\\end");
        j.field_u64("count", 42);
        j.field_f64("pct", 12.34);
        j.field_bool("ok", true);
        j.field_arr_begin("nums");
        j.u64_val(1);
        j.u64_val(2);
        j.arr_end();
        j.field_obj_begin("nested");
        j.field_opt_str("err", None);
        j.obj_end();
        j.obj_end();
        assert_eq!(
            j.finish(),
            "{\"msg\":\"hi \\\"ncue\\\"\\nline2\\\\end\",\"count\":42,\"pct\":12.3,\"ok\":true,\"nums\":[1,2],\"nested\":{\"err\":null}}"
        );
    }
}
