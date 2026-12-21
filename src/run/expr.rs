//! Safe typed expression and `{{...}}` template evaluator with taint tracking.
//!
//! Expressions are strictly declarative (no shell, no code execution, bounded depth/steps).
//! Taint enforcement prevents untrusted agent or external data from flowing into command
//! arguments, URLs, or file paths, and prevents secrets from leaking into prompts or messages.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::report;
use super::session::{default_redactor, sanitize_multiline};
use crate::model::{
    AgentProfile, FlowNode, NodeKind, PortSpec, Run, RunTriggerKind, Taint, TypedValue, ValueType,
};

const MAX_TOKENS: usize = 256;
const MAX_DEPTH: usize = 32;
const MAX_TEMPLATE_BYTES: usize = 64 * 1024;

/// Destination sink controlling taint enforcement when rendering `{{...}}` templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkKind {
    /// Agent prompt instructions: allows untrusted data (sanitized), refuses secrets.
    Prompt,
    /// Outbound human message (e.g. Discord): allows redacted/sanitized data, refuses secrets.
    Message,
    /// File contents, HTTP headers, or HTTP request bodies: refuses secrets.
    FileOrBody,
    /// External command arguments: refuses untrusted agent/external data and secrets.
    CommandArg,
    /// URLs or filesystem paths: refuses untrusted agent/external data and secrets.
    UrlOrPath,
    /// HTTP authorization header resolved only inside the backend.
    #[cfg(test)]
    HttpHeaderAuth,
    /// Intermediate structured data value (preserves merged taint).
    Data,
}

/// Runtime evaluation scope populated from a run's completed nodes and optional loop item.
#[derive(Clone, Debug, Default)]
pub struct ExprContext {
    pub outputs: BTreeMap<String, BTreeMap<String, TypedValue>>,
    pub run_inputs: BTreeMap<String, Value>,
    pub run_inputs_taint: Taint,
    pub loop_item: Option<TypedValue>,
    pub loop_index: Option<usize>,
}

impl ExprContext {
    pub fn from_run(run: &Run) -> Self {
        let mut outputs = BTreeMap::new();
        for state in &run.nodes {
            if !state.outputs.is_empty() {
                outputs.insert(state.node_id.clone(), state.outputs.clone());
            } else if let Some(first) = state.reports.first()
                && let Ok(val) = serde_json::from_str::<Value>(first)
            {
                let mut map = BTreeMap::new();
                if let Some(obj) = val.as_object() {
                    for (k, v) in obj {
                        map.insert(
                            k.clone(),
                            typed_from_value(v.clone(), Taint::UntrustedAgent),
                        );
                    }
                }
                map.insert(
                    "json".into(),
                    TypedValue::new(ValueType::Json, val, Taint::UntrustedAgent),
                );
                outputs.insert(state.node_id.clone(), map);
            }
        }
        let run_inputs_taint = if run.trigger.kind == RunTriggerKind::Manual {
            Taint::Trusted
        } else {
            Taint::UntrustedExternal
        };
        Self {
            outputs,
            run_inputs: run.run_inputs.clone(),
            run_inputs_taint,
            loop_item: None,
            loop_index: None,
        }
    }

    pub fn from_maps(
        outputs: BTreeMap<String, BTreeMap<String, TypedValue>>,
        run_inputs: BTreeMap<String, Value>,
    ) -> Self {
        Self {
            outputs,
            run_inputs,
            run_inputs_taint: Taint::Trusted,
            loop_item: None,
            loop_index: None,
        }
    }

    fn resolve_path(&self, path: &[PathSeg]) -> TypedValue {
        let Some(PathSeg::Field(root)) = path.first() else {
            return TypedValue::new(ValueType::Any, Value::Null, Taint::Trusted);
        };
        let (mut val, taint) = if root == "inputs" {
            let v = if path.len() >= 2 {
                match &path[1] {
                    PathSeg::Field(k) => self.run_inputs.get(k).cloned().unwrap_or(Value::Null),
                    PathSeg::Index(_) => Value::Null,
                }
            } else {
                Value::Object(Map::from_iter(
                    self.run_inputs.iter().map(|(k, v)| (k.clone(), v.clone())),
                ))
            };
            let rest = if path.len() >= 2 { &path[2..] } else { &[] };
            (walk(v, rest), self.run_inputs_taint)
        } else if root == "loop" {
            let Some(PathSeg::Field(sub)) = path.get(1) else {
                return TypedValue::new(ValueType::Any, Value::Null, Taint::Trusted);
            };
            if sub == "index" {
                let idx = self.loop_index.unwrap_or(0);
                return TypedValue::new(ValueType::Number, Value::from(idx as u64), Taint::Trusted);
            }
            if sub == "item" {
                let item = self.loop_item.clone().unwrap_or_default();
                (walk(item.value, &path[2..]), item.taint)
            } else {
                (Value::Null, Taint::Trusted)
            }
        } else if let Some(ports) = self.outputs.get(root) {
            if path.len() == 1 {
                let mut obj = Map::new();
                let mut taint = Taint::Trusted;
                for (k, tv) in ports {
                    obj.insert(k.clone(), tv.value.clone());
                    taint = taint.merge(tv.taint);
                }
                (Value::Object(obj), taint)
            } else if let PathSeg::Field(port) = &path[1] {
                if let Some(tv) = ports.get(port) {
                    (walk(tv.value.clone(), &path[2..]), tv.taint)
                } else if let Some(json_tv) = ports.get("json") {
                    (walk(json_tv.value.clone(), &path[1..]), json_tv.taint)
                } else {
                    (Value::Null, Taint::Trusted)
                }
            } else {
                (Value::Null, Taint::Trusted)
            }
        } else {
            (Value::Null, Taint::Trusted)
        };

        if matches!(val, Value::Null) {
            val = Value::Null;
        }
        typed_from_value(val, taint)
    }
}

fn walk(mut val: Value, segs: &[PathSeg]) -> Value {
    for seg in segs {
        match (seg, &val) {
            (PathSeg::Field(f), Value::Array(arr)) if f == "length" => {
                val = Value::from(arr.len() as u64);
            }
            (PathSeg::Field(f), Value::String(s)) if f == "length" => {
                val = Value::from(s.chars().count() as u64);
            }
            (PathSeg::Field(f), Value::Object(obj)) if f == "length" && !obj.contains_key(f) => {
                val = Value::from(obj.len() as u64);
            }
            (PathSeg::Field(f), Value::Object(obj)) => {
                val = obj.get(f).cloned().unwrap_or(Value::Null);
            }
            (PathSeg::Index(i), Value::Array(arr)) => {
                val = arr.get(*i).cloned().unwrap_or(Value::Null);
            }
            _ => return Value::Null,
        }
    }
    val
}

pub fn typed_from_value(value: Value, taint: Taint) -> TypedValue {
    let vt = match &value {
        Value::String(_) => ValueType::Text,
        Value::Number(_) => ValueType::Number,
        Value::Bool(_) => ValueType::Boolean,
        Value::Array(_) => ValueType::List,
        Value::Object(_) => ValueType::Json,
        Value::Null => ValueType::Any,
    };
    TypedValue::new(vt, value, taint)
}

pub fn value_to_display(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => {
            if items.iter().all(|v| v.is_string()) {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                serde_json::to_string_pretty(val).unwrap_or_default()
            }
        }
        Value::Object(_) => serde_json::to_string_pretty(val).unwrap_or_default(),
    }
}

pub fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn check_sink(sink: SinkKind, taint: Taint) -> Result<(), &'static str> {
    match sink {
        SinkKind::Data => Ok(()),
        #[cfg(test)]
        SinkKind::HttpHeaderAuth => Ok(()),
        SinkKind::Prompt | SinkKind::Message | SinkKind::FileOrBody => {
            if taint == Taint::Secret {
                Err("untrusted_input")
            } else {
                Ok(())
            }
        }
        SinkKind::CommandArg | SinkKind::UrlOrPath => {
            if taint == Taint::Secret || taint.is_untrusted() {
                Err("untrusted_input")
            } else {
                Ok(())
            }
        }
    }
}

/// Validates expression syntax without evaluating any external data.
pub fn validate_expr(expr: &str) -> Result<(), &'static str> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("expression_invalid");
    }
    let inner = strip_braces(trimmed);
    let tokens = tokenize(inner)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        ctx: &ExprContext::default(),
        depth: 0,
    };
    let _ = parser.parse_or()?;
    if parser.pos != parser.tokens.len() {
        return Err("expression_invalid");
    }
    Ok(())
}

/// Evaluates an expression (with or without outer `{{ }}`) against `ctx`.
pub fn eval_expr(expr: &str, ctx: &ExprContext) -> Result<TypedValue, &'static str> {
    let inner = strip_braces(expr.trim());
    if inner.is_empty() {
        return Err("expression_invalid");
    }
    let tokens = tokenize(inner)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        ctx,
        depth: 0,
    };
    let result = parser.parse_or()?;
    if parser.pos != parser.tokens.len() {
        return Err("expression_invalid");
    }
    Ok(result)
}

/// Evaluates a boolean condition expression.
pub fn eval_bool(expr: &str, ctx: &ExprContext) -> Result<(bool, Taint), &'static str> {
    let tv = eval_expr(expr, ctx)?;
    Ok((is_truthy(&tv.value), tv.taint))
}

fn truncate_utf8(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

/// Renders a template containing `{{expr}}` placeholders, enforcing `sink` taint rules.
pub fn render_template(
    template: &str,
    ctx: &ExprContext,
    sink: SinkKind,
) -> Result<(String, Taint), &'static str> {
    let mut out = String::with_capacity(template.len().min(MAX_TEMPLATE_BYTES));
    let mut taint = Taint::Trusted;
    let mut rest = template;
    let mut truncated = false;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        if out.len() >= MAX_TEMPLATE_BYTES {
            truncate_utf8(&mut out, MAX_TEMPLATE_BYTES);
            truncated = true;
            break;
        }
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            return Err("expression_invalid");
        };
        let expr = after[..close].trim();
        let tv = eval_expr(expr, ctx)?;
        check_sink(sink, tv.taint)?;
        taint = taint.merge(tv.taint);
        let text = value_to_display(&tv.value);
        let cleaned = match sink {
            SinkKind::Prompt | SinkKind::Message => {
                sanitize_multiline(&default_redactor(), &text, MAX_TEMPLATE_BYTES)
            }
            _ => text,
        };
        out.push_str(&cleaned);
        if out.len() >= MAX_TEMPLATE_BYTES {
            truncate_utf8(&mut out, MAX_TEMPLATE_BYTES);
            truncated = true;
            break;
        }
        rest = &after[close + 2..];
    }
    if !truncated {
        out.push_str(rest);
        truncate_utf8(&mut out, MAX_TEMPLATE_BYTES);
    }
    if matches!(sink, SinkKind::Message) {
        out = sanitize_multiline(&default_redactor(), &out, MAX_TEMPLATE_BYTES);
    }
    Ok((out, taint))
}

/// Validates every `{{...}}` expression inside `template`.
pub fn validate_template(template: &str) -> Result<(), &'static str> {
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            return Err("expression_invalid");
        };
        validate_expr(&after[..close])?;
        rest = &after[close + 2..];
    }
    Ok(())
}

fn strip_braces(s: &str) -> &str {
    s.strip_prefix("{{")
        .and_then(|r| r.strip_suffix("}}"))
        .map(str::trim)
        .unwrap_or(s)
}

// ---- Tokenizer & Recursive-Descent Parser ----------------------------------

#[derive(Clone, Debug, PartialEq)]
enum PathSeg {
    Field(String),
    Index(usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
    Ident(String),
    Dot,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Comma,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
    Not,
    Contains,
    Minus,
}

fn tokenize(input: &str) -> Result<Vec<Tok>, &'static str> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        if out.len() >= MAX_TOKENS {
            return Err("expression_invalid");
        }
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'.' => {
                out.push(Tok::Dot);
                i += 1;
            }
            b'[' => {
                out.push(Tok::LBracket);
                i += 1;
            }
            b']' => {
                out.push(Tok::RBracket);
                i += 1;
            }
            b'(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            b')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            b',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            b'-' => {
                out.push(Tok::Minus);
                i += 1;
            }
            b'=' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(Tok::EqEq);
                i += 2;
            }
            b'!' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(Tok::NotEq);
                i += 2;
            }
            b'!' => {
                out.push(Tok::Not);
                i += 1;
            }
            b'<' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(Tok::LtEq);
                i += 2;
            }
            b'<' => {
                out.push(Tok::Lt);
                i += 1;
            }
            b'>' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(Tok::GtEq);
                i += 2;
            }
            b'>' => {
                out.push(Tok::Gt);
                i += 1;
            }
            b'&' if bytes.get(i + 1) == Some(&b'&') => {
                out.push(Tok::And);
                i += 2;
            }
            b'|' if bytes.get(i + 1) == Some(&b'|') => {
                out.push(Tok::Or);
                i += 2;
            }
            b'"' | b'\'' => {
                let quote = b;
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                        let esc = bytes[i];
                        s.push(match esc {
                            b'n' => '\n',
                            b't' => '\t',
                            b'r' => '\r',
                            other => other as char,
                        });
                        i += 1;
                    } else if c == quote {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        let ch = input[i..].chars().next().ok_or("expression_invalid")?;
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err("expression_invalid");
                }
                out.push(Tok::Str(s));
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                let n: f64 = input[start..i].parse().map_err(|_| "expression_invalid")?;
                out.push(Tok::Num(n));
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-'))
                {
                    // Avoid swallowing a hyphen when it isn't part of an identifier step id.
                    if bytes[i] == b'-'
                        && bytes.get(i + 1).is_none_or(|n| !n.is_ascii_alphanumeric())
                    {
                        break;
                    }
                    i += 1;
                }
                let word = &input[start..i];
                out.push(match word {
                    "true" => Tok::Bool(true),
                    "false" => Tok::Bool(false),
                    "null" => Tok::Null,
                    "contains" => Tok::Contains,
                    _ => Tok::Ident(word.to_owned()),
                });
            }
            _ => return Err("expression_invalid"),
        }
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [Tok],
    pos: usize,
    ctx: &'a ExprContext,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) -> Option<Tok> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn enter(&mut self) -> Result<(), &'static str> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err("expression_invalid")
        } else {
            Ok(())
        }
    }

    fn parse_or(&mut self) -> Result<TypedValue, &'static str> {
        self.enter()?;
        let mut left = self.parse_and()?;
        while self.peek() == Some(&Tok::Or) {
            self.bump();
            let right = self.parse_and()?;
            let taint = left.taint.merge(right.taint);
            left = TypedValue::new(
                ValueType::Boolean,
                Value::Bool(is_truthy(&left.value) || is_truthy(&right.value)),
                taint,
            );
        }
        self.depth -= 1;
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<TypedValue, &'static str> {
        self.enter()?;
        let mut left = self.parse_cmp()?;
        while self.peek() == Some(&Tok::And) {
            self.bump();
            let right = self.parse_cmp()?;
            let taint = left.taint.merge(right.taint);
            left = TypedValue::new(
                ValueType::Boolean,
                Value::Bool(is_truthy(&left.value) && is_truthy(&right.value)),
                taint,
            );
        }
        self.depth -= 1;
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<TypedValue, &'static str> {
        let left = self.parse_unary()?;
        let op = match self.peek() {
            Some(Tok::EqEq) => Tok::EqEq,
            Some(Tok::NotEq) => Tok::NotEq,
            Some(Tok::Lt) => Tok::Lt,
            Some(Tok::LtEq) => Tok::LtEq,
            Some(Tok::Gt) => Tok::Gt,
            Some(Tok::GtEq) => Tok::GtEq,
            Some(Tok::Contains) => Tok::Contains,
            _ => return Ok(left),
        };
        self.bump();
        let right = self.parse_unary()?;
        let taint = left.taint.merge(right.taint);
        let b = match op {
            Tok::EqEq => values_equal(&left.value, &right.value),
            Tok::NotEq => !values_equal(&left.value, &right.value),
            Tok::Lt => compare_num(&left.value, &right.value).is_some_and(|o| o.is_lt()),
            Tok::LtEq => compare_num(&left.value, &right.value).is_some_and(|o| !o.is_gt()),
            Tok::Gt => compare_num(&left.value, &right.value).is_some_and(|o| o.is_gt()),
            Tok::GtEq => compare_num(&left.value, &right.value).is_some_and(|o| !o.is_lt()),
            Tok::Contains => value_contains(&left.value, &right.value),
            _ => false,
        };
        Ok(TypedValue::new(ValueType::Boolean, Value::Bool(b), taint))
    }

    fn parse_unary(&mut self) -> Result<TypedValue, &'static str> {
        match self.peek() {
            Some(Tok::Not) => {
                self.bump();
                let v = self.parse_unary()?;
                Ok(TypedValue::new(
                    ValueType::Boolean,
                    Value::Bool(!is_truthy(&v.value)),
                    v.taint,
                ))
            }
            Some(Tok::Minus) => {
                self.bump();
                let v = self.parse_unary()?;
                let n = v.value.as_f64().ok_or("expression_invalid")?;
                Ok(TypedValue::new(ValueType::Number, Value::from(-n), v.taint))
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<TypedValue, &'static str> {
        match self.bump() {
            Some(Tok::Str(s)) => Ok(TypedValue::new(
                ValueType::Text,
                Value::String(s),
                Taint::Trusted,
            )),
            Some(Tok::Num(n)) => {
                let v = if n.fract() == 0.0 && n.is_finite() && n >= 0.0 && n <= u64::MAX as f64 {
                    Value::from(n as u64)
                } else {
                    Value::from(n)
                };
                Ok(TypedValue::new(ValueType::Number, v, Taint::Trusted))
            }
            Some(Tok::Bool(b)) => Ok(TypedValue::new(
                ValueType::Boolean,
                Value::Bool(b),
                Taint::Trusted,
            )),
            Some(Tok::Null) => Ok(TypedValue::new(ValueType::Any, Value::Null, Taint::Trusted)),
            Some(Tok::LParen) => {
                let inner = self.parse_or()?;
                if self.bump() != Some(Tok::RParen) {
                    return Err("expression_invalid");
                }
                Ok(inner)
            }
            Some(Tok::LBracket) => {
                let mut items = Vec::new();
                let mut taint = Taint::Trusted;
                if self.peek() != Some(&Tok::RBracket) {
                    loop {
                        let item = self.parse_or()?;
                        taint = taint.merge(item.taint);
                        items.push(item.value);
                        if self.peek() == Some(&Tok::Comma) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                }
                if self.bump() != Some(Tok::RBracket) {
                    return Err("expression_invalid");
                }
                Ok(TypedValue::new(ValueType::List, Value::Array(items), taint))
            }
            Some(Tok::Ident(name)) if name == "is_empty" && self.peek() == Some(&Tok::LParen) => {
                self.bump();
                let arg = self.parse_or()?;
                if self.bump() != Some(Tok::RParen) {
                    return Err("expression_invalid");
                }
                let empty = match &arg.value {
                    Value::Null => true,
                    Value::String(s) => s.trim().is_empty(),
                    Value::Array(a) => a.is_empty(),
                    Value::Object(o) => o.is_empty(),
                    _ => false,
                };
                Ok(TypedValue::new(
                    ValueType::Boolean,
                    Value::Bool(empty),
                    arg.taint,
                ))
            }
            Some(Tok::Ident(name)) => {
                let mut path = vec![PathSeg::Field(name)];
                loop {
                    match self.peek() {
                        Some(Tok::Dot) => {
                            self.bump();
                            match self.bump() {
                                Some(Tok::Ident(field)) => path.push(PathSeg::Field(field)),
                                Some(Tok::Contains) => path.push(PathSeg::Field("contains".into())),
                                _ => return Err("expression_invalid"),
                            }
                        }
                        Some(Tok::LBracket) => {
                            self.bump();
                            let idx = match self.bump() {
                                Some(Tok::Num(n)) if n >= 0.0 && n.fract() == 0.0 => n as usize,
                                Some(Tok::Str(k)) => {
                                    path.push(PathSeg::Field(k));
                                    if self.bump() != Some(Tok::RBracket) {
                                        return Err("expression_invalid");
                                    }
                                    continue;
                                }
                                _ => return Err("expression_invalid"),
                            };
                            if self.bump() != Some(Tok::RBracket) {
                                return Err("expression_invalid");
                            }
                            path.push(PathSeg::Index(idx));
                        }
                        _ => break,
                    }
                }
                Ok(self.ctx.resolve_path(&path))
            }
            _ => Err("expression_invalid"),
        }
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < f64::EPSILON,
        _ => false,
    }
}

fn compare_num(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    let x = a.as_f64()?;
    let y = b.as_f64()?;
    x.partial_cmp(&y)
}

fn value_contains(haystack: &Value, needle: &Value) -> bool {
    match haystack {
        Value::String(s) => s.contains(&value_to_display(needle)),
        Value::Array(arr) => arr.iter().any(|item| values_equal(item, needle)),
        Value::Object(obj) => obj.contains_key(&value_to_display(needle)),
        _ => false,
    }
}

// ---- Typed output extraction & port specs ----------------------------------

/// Extracts typed, taint-tagged outputs from a finished agent report.
pub fn extract_agent_outputs(schema: &str, report_text: &str) -> BTreeMap<String, TypedValue> {
    let mut out = BTreeMap::new();
    let taint = Taint::UntrustedAgent;
    if let Ok(val) = serde_json::from_str::<Value>(report_text) {
        if let Some(obj) = val.as_object() {
            match schema {
                report::REVIEW => {
                    if let Some(v) = obj.get("verdict") {
                        out.insert(
                            "verdict".into(),
                            TypedValue::new(ValueType::Text, v.clone(), taint),
                        );
                    }
                    if let Some(f) = obj.get("findings") {
                        out.insert(
                            "findings".into(),
                            TypedValue::new(ValueType::List, f.clone(), taint),
                        );
                    }
                    if let Some(s) = obj.get("summary") {
                        out.insert(
                            "summary".into(),
                            TypedValue::new(ValueType::Text, s.clone(), taint),
                        );
                    }
                }
                report::PLAN => {
                    if let Some(items) = obj.get("items") {
                        out.insert(
                            "items".into(),
                            TypedValue::new(ValueType::List, items.clone(), taint),
                        );
                    }
                    if let Some(s) = obj.get("summary") {
                        out.insert(
                            "summary".into(),
                            TypedValue::new(ValueType::Text, s.clone(), taint),
                        );
                    }
                }
                report::DECISION => {
                    if let Some(c) = obj.get("choice") {
                        out.insert(
                            "choice".into(),
                            TypedValue::new(ValueType::Text, c.clone(), taint),
                        );
                    }
                    if let Some(r) = obj.get("rationale") {
                        out.insert(
                            "rationale".into(),
                            TypedValue::new(ValueType::Text, r.clone(), taint),
                        );
                    }
                }
                _ => {
                    for (k, v) in obj {
                        out.insert(k.clone(), typed_from_value(v.clone(), taint));
                    }
                }
            }
        }
        out.insert("json".into(), TypedValue::new(ValueType::Json, val, taint));
    } else {
        out.insert(
            "summary".into(),
            TypedValue::new(
                ValueType::Text,
                Value::String(report_text.to_owned()),
                taint,
            ),
        );
    }
    out
}

/// Declares the typed output ports exposed by `node` for autocomplete and canvas rendering.
pub fn output_ports(node: &FlowNode, profiles: &[AgentProfile]) -> Vec<PortSpec> {
    let p = |name: &str, vt: ValueType| PortSpec {
        name: name.to_owned(),
        label: name.to_owned(),
        value_type: vt,
        required: false,
    };
    match node.kind {
        NodeKind::Agent => {
            let schema = node
                .profile_id
                .as_ref()
                .and_then(|id| profiles.iter().find(|pr| &pr.id == id))
                .map(|pr| pr.output_schema.as_str())
                .unwrap_or("");
            match schema {
                report::REVIEW => vec![
                    p("verdict", ValueType::Text),
                    p("findings", ValueType::List),
                    p("summary", ValueType::Text),
                ],
                report::PLAN => vec![p("items", ValueType::List), p("summary", ValueType::Text)],
                report::DECISION => {
                    vec![
                        p("choice", ValueType::Text),
                        p("rationale", ValueType::Text),
                    ]
                }
                _ => vec![p("summary", ValueType::Text), p("json", ValueType::Json)],
            }
        }
        NodeKind::TestPipeline => vec![
            p("passed", ValueType::Boolean),
            p("report", ValueType::Text),
        ],
        NodeKind::SourceControl => vec![
            p("branch", ValueType::Branch),
            p("pr_url", ValueType::Pr),
            p("pr_number", ValueType::Number),
            p("ci_status", ValueType::CiStatus),
        ],
        NodeKind::Integration => vec![p("branch", ValueType::Branch)],
        NodeKind::DynamicFanout => vec![p("items", ValueType::List)],
        NodeKind::OrchestratorDecision => vec![p("choice", ValueType::Text)],
        NodeKind::Condition => node
            .config
            .condition
            .branches
            .iter()
            .map(|b| p(&b.when, ValueType::Any))
            .collect(),
        NodeKind::Loop => vec![p("items", ValueType::List), p("count", ValueType::Number)],
        NodeKind::File => vec![
            p("text", ValueType::Text),
            p("data", ValueType::Json),
            p("path", ValueType::File),
            p("files", ValueType::List),
        ],
        NodeKind::Transform => vec![
            p("data", ValueType::Json),
            p("text", ValueType::Text),
            p("count", ValueType::Number),
        ],
        NodeKind::Command => vec![
            p("stdout", ValueType::Text),
            p("stderr", ValueType::Text),
            p("exit_code", ValueType::Number),
        ],
        NodeKind::HttpRequest => vec![
            p("status", ValueType::Number),
            p("ok", ValueType::Boolean),
            p("body", ValueType::Text),
            p("json", ValueType::Json),
        ],
        NodeKind::GitHub => vec![
            p("issue_number", ValueType::Number),
            p("issue_url", ValueType::Text),
            p("pr_number", ValueType::Number),
            p("pr_url", ValueType::Pr),
            p("ci_status", ValueType::CiStatus),
            p("merged", ValueType::Boolean),
            p("json", ValueType::Json),
        ],
        NodeKind::DiscordWebhook => vec![
            p("sent", ValueType::Boolean),
            p("status", ValueType::Number),
            p("preview", ValueType::Text),
        ],
        NodeKind::HumanApproval | NodeKind::Join => vec![],
    }
}

/// Returns `{{node.port}}` suggestions from strict upstream ancestors compatible with `expected`.
pub fn compatible_suggestions(
    nodes: &[FlowNode],
    profiles: &[AgentProfile],
    expected: ValueType,
    exclude_node: &str,
) -> Vec<(String, String, ValueType)> {
    let by_id: std::collections::HashMap<&str, &FlowNode> =
        nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut ancestors = std::collections::HashSet::new();
    let mut stack: Vec<&str> = by_id
        .get(exclude_node)
        .map(|n| n.depends_on.iter().map(String::as_str).collect())
        .unwrap_or_default();
    while let Some(dep) = stack.pop() {
        if dep == exclude_node || !by_id.contains_key(dep) || !ancestors.insert(dep) {
            continue;
        }
        if let Some(node) = by_id.get(dep) {
            stack.extend(node.depends_on.iter().map(String::as_str));
        }
    }

    let mut out = Vec::new();
    for node in nodes {
        if !ancestors.contains(node.id.as_str()) {
            continue;
        }
        for port in output_ports(node, profiles) {
            if port.value_type.is_compatible_with(expected) {
                out.push((
                    node.id.clone(),
                    format!("{{{{{}.{}}}}}", node.id, port.name),
                    port.value_type,
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_ctx() -> ExprContext {
        let mut review = BTreeMap::new();
        review.insert(
            "verdict".into(),
            TypedValue::new(
                ValueType::Text,
                json!("changes_requested"),
                Taint::UntrustedAgent,
            ),
        );
        review.insert(
            "findings".into(),
            TypedValue::new(
                ValueType::List,
                json!(["Fix null check", "Add test"]),
                Taint::UntrustedAgent,
            ),
        );
        let mut metrics = BTreeMap::new();
        metrics.insert(
            "count".into(),
            TypedValue::new(ValueType::Number, json!(5), Taint::Trusted),
        );
        metrics.insert(
            "token".into(),
            TypedValue::new(ValueType::Text, json!("ghp_secret123"), Taint::Secret),
        );
        let mut outputs = BTreeMap::new();
        outputs.insert("review".into(), review);
        outputs.insert("metrics".into(), metrics);
        let mut inputs = BTreeMap::new();
        inputs.insert("env".into(), json!("staging"));
        ExprContext::from_maps(outputs, inputs)
    }

    #[test]
    fn evaluates_paths_comparisons_and_boolean_ops() {
        let ctx = sample_ctx();
        assert_eq!(
            eval_bool(
                "review.verdict == \"changes_requested\" && metrics.count >= 3",
                &ctx
            ),
            Ok((true, Taint::UntrustedAgent))
        );
        assert_eq!(
            eval_bool("review.findings.length == 2 && !is_empty(inputs.env)", &ctx),
            Ok((true, Taint::UntrustedAgent))
        );
        assert_eq!(
            eval_expr("review.findings[0]", &ctx).unwrap().value,
            json!("Fix null check")
        );
        assert_eq!(
            eval_bool("review.findings contains \"Add test\"", &ctx),
            Ok((true, Taint::UntrustedAgent))
        );
        assert!(validate_expr("a == ").is_err());
    }

    #[test]
    fn enforces_sink_taint_rules() {
        let ctx = sample_ctx();
        // Prompt accepts untrusted agent findings.
        let (rendered, taint) =
            render_template("Fix: {{review.findings}}", &ctx, SinkKind::Prompt).unwrap();
        assert!(rendered.contains("Fix null check"));
        assert_eq!(taint, Taint::UntrustedAgent);

        // CommandArg and UrlOrPath refuse untrusted agent data.
        assert_eq!(
            render_template("--fix {{review.verdict}}", &ctx, SinkKind::CommandArg),
            Err("untrusted_input")
        );
        assert_eq!(
            render_template("/items/{{review.verdict}}", &ctx, SinkKind::UrlOrPath),
            Err("untrusted_input")
        );
        // CommandArg accepts trusted inputs.
        assert_eq!(
            render_template("--env={{inputs.env}}", &ctx, SinkKind::CommandArg),
            Ok(("--env=staging".into(), Taint::Trusted))
        );
        // Prompt and Message refuse secrets.
        assert_eq!(
            render_template("tok={{metrics.token}}", &ctx, SinkKind::Prompt),
            Err("untrusted_input")
        );
        assert_eq!(
            render_template("tok={{metrics.token}}", &ctx, SinkKind::Message),
            Err("untrusted_input")
        );
        // HttpHeaderAuth allows secrets at execution time.
        assert_eq!(
            render_template("Bearer {{metrics.token}}", &ctx, SinkKind::HttpHeaderAuth),
            Ok(("Bearer ghp_secret123".into(), Taint::Secret))
        );
    }

    #[test]
    fn extracts_review_outputs_and_suggests_compatible_ports() {
        let outputs = extract_agent_outputs(
            report::REVIEW,
            r#"{"verdict":"approved","findings":["Minor nit"],"summary":"Looks good"}"#,
        );
        assert_eq!(outputs["verdict"].value_type, ValueType::Text);
        assert_eq!(outputs["findings"].value_type, ValueType::List);
        assert_eq!(outputs["verdict"].taint, Taint::UntrustedAgent);
    }

    #[test]
    fn compatible_suggestions_only_returns_strict_ancestors() {
        let mut a = FlowNode::new("a", NodeKind::File);
        a.depends_on = vec![];
        let mut b = FlowNode::new("b", NodeKind::Transform);
        b.depends_on = vec!["a".into()];
        let mut c = FlowNode::new("c", NodeKind::Transform);
        c.depends_on = vec!["b".into()];
        let suggestions = compatible_suggestions(&[a, b, c], &[], ValueType::Any, "b");
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().all(|(id, _, _)| id == "a"));
    }

    #[test]
    fn render_template_truncates_utf8_safely_and_enforces_file_or_body_sink() {
        let ctx = sample_ctx();
        // Secret refused by FileOrBody sink.
        assert_eq!(
            render_template("secret={{metrics.token}}", &ctx, SinkKind::FileOrBody),
            Err("untrusted_input")
        );
        // Multibyte UTF-8 right across the 64 KiB boundary never panics or exceeds cap.
        let mut tpl = "a".repeat(MAX_TEMPLATE_BYTES - 1);
        tpl.push('é');
        tpl.push_str("tail-after-cap");
        let (rendered, _) = render_template(&tpl, &ctx, SinkKind::Prompt).unwrap();
        assert!(rendered.len() <= MAX_TEMPLATE_BYTES);
        assert!(!rendered.contains("tail-after-cap"));

        // Non-manual trigger inputs are marked UntrustedExternal.
        let mut triggered_ctx = ExprContext::from_maps(BTreeMap::new(), {
            let mut m = BTreeMap::new();
            m.insert("path".into(), json!("inbox.csv"));
            m
        });
        triggered_ctx.run_inputs_taint = Taint::UntrustedExternal;
        assert_eq!(
            render_template("{{inputs.path}}", &triggered_ctx, SinkKind::UrlOrPath),
            Err("untrusted_input")
        );
    }
}
