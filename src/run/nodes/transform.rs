//! `NodeKind::Transform` execution: pure structured data transformations without network or shell.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::csv;
use crate::model::{Taint, TransformNodeConfig, TransformOp, TypedValue, ValueType};
use crate::run::expr::{
    ExprContext, SinkKind, eval_expr, render_template, typed_from_value, value_to_display,
};

pub fn execute_transform_node(
    cfg: &TransformNodeConfig,
    ctx: &ExprContext,
) -> Result<BTreeMap<String, TypedValue>, &'static str> {
    let input = if cfg.input_expr.trim().is_empty() {
        TypedValue::new(ValueType::Any, Value::Null, Taint::Trusted)
    } else {
        eval_expr(&cfg.input_expr, ctx)?
    };
    let delim = if cfg.delimiter == "\\t" || cfg.delimiter == "\t" {
        '\t'
    } else {
        cfg.delimiter.chars().next().unwrap_or(',')
    };
    let mut taint = input.taint;
    let (data, text, count) = match cfg.op {
        TransformOp::ParseJson => {
            let raw = value_to_display(&input.value);
            let parsed: Value = serde_json::from_str(&raw).map_err(|_| "transform_failed")?;
            let c = item_count(&parsed);
            (parsed, raw, c)
        }
        TransformOp::ParseCsv => {
            let raw = value_to_display(&input.value);
            let rows = csv::parse_records(&raw, delim);
            let c = rows.len();
            let val = Value::Array(rows);
            let pretty = serde_json::to_string_pretty(&val).unwrap_or_default();
            (val, pretty, c)
        }
        TransformOp::FormatJson => {
            let pretty =
                serde_json::to_string_pretty(&input.value).map_err(|_| "transform_failed")?;
            let c = item_count(&input.value);
            (input.value, pretty, c)
        }
        TransformOp::FormatCsv => {
            let arr = input.value.as_array().ok_or("transform_failed")?;
            let csv_text = csv::format_records(arr, delim);
            (input.value.clone(), csv_text, arr.len())
        }
        TransformOp::Filter => {
            let arr = input.value.as_array().ok_or("transform_failed")?;
            let field = cfg.field.trim();
            let expected = cfg.value.trim();
            let filtered: Vec<Value> = arr
                .iter()
                .filter(|item| {
                    if field.is_empty() {
                        value_to_display(item) == expected
                    } else {
                        item.as_object()
                            .and_then(|o| o.get(field))
                            .is_some_and(|v| value_to_display(v) == expected)
                    }
                })
                .cloned()
                .collect();
            let c = filtered.len();
            let val = Value::Array(filtered);
            let text = serde_json::to_string_pretty(&val).unwrap_or_default();
            (val, text, c)
        }
        TransformOp::MapFields => {
            let arr = input.value.as_array().ok_or("transform_failed")?;
            let pairs: Vec<(&str, &str)> = cfg
                .value
                .split(',')
                .filter_map(|p| {
                    let (dst, src) = p.split_once('=')?;
                    Some((dst.trim(), src.trim()))
                })
                .collect();
            let mapped: Vec<Value> = arr
                .iter()
                .map(|item| {
                    let mut out = Map::new();
                    if let Some(obj) = item.as_object() {
                        for (dst, src) in &pairs {
                            let val = obj.get(*src).cloned().unwrap_or(Value::Null);
                            out.insert((*dst).to_owned(), val);
                        }
                    }
                    Value::Object(out)
                })
                .collect();
            let c = mapped.len();
            let val = Value::Array(mapped);
            let text = serde_json::to_string_pretty(&val).unwrap_or_default();
            (val, text, c)
        }
        TransformOp::Template => {
            let (rendered, t) = render_template(&cfg.template, ctx, SinkKind::Data)?;
            taint = taint.merge(t);
            let lines = rendered.lines().count();
            (Value::String(rendered.clone()), rendered, lines)
        }
        TransformOp::Aggregate => {
            let arr = input.value.as_array().ok_or("transform_failed")?;
            let field = cfg.field.trim();
            let mut sum = 0.0f64;
            let mut numeric = 0usize;
            for item in arr {
                let candidate = if field.is_empty() {
                    Some(item)
                } else {
                    item.as_object().and_then(|o| o.get(field))
                };
                if let Some(n) = candidate.and_then(Value::as_f64) {
                    sum += n;
                    numeric += 1;
                }
            }
            let mut summary = Map::new();
            summary.insert("count".into(), Value::from(arr.len() as u64));
            if numeric > 0 {
                summary.insert("sum".into(), Value::from(sum));
                summary.insert("avg".into(), Value::from(sum / numeric as f64));
            }
            let val = Value::Object(summary);
            let text = serde_json::to_string_pretty(&val).unwrap_or_default();
            (val, text, arr.len())
        }
    };

    let mut out = BTreeMap::new();
    out.insert("data".into(), typed_from_value(data, taint));
    out.insert(
        "text".into(),
        TypedValue::new(ValueType::Text, Value::String(text), taint),
    );
    out.insert(
        "count".into(),
        TypedValue::new(ValueType::Number, Value::from(count as u64), taint),
    );
    Ok(out)
}

fn item_count(v: &Value) -> usize {
    match v {
        Value::Array(a) => a.len(),
        Value::Object(o) => o.len(),
        Value::Null => 0,
        _ => 1,
    }
}
