//! Pure-Rust RFC-4180 CSV/TSV parser and formatter (supports quotes, escaped `""`, newlines).

use serde_json::{Map, Value};

/// Parses CSV/TSV text into a JSON array of objects using the first row as headers.
pub fn parse_records(input: &str, delimiter: char) -> Vec<Value> {
    let rows = parse_rows(input, delimiter);
    let Some((headers, body)) = rows.split_first() else {
        return Vec::new();
    };
    body.iter()
        .map(|row| {
            let mut obj = Map::new();
            for (i, header) in headers.iter().enumerate() {
                let key = if header.is_empty() {
                    format!("col_{i}")
                } else {
                    header.clone()
                };
                let raw = row.get(i).map(String::as_str).unwrap_or("");
                let val = if let Ok(n) = raw.parse::<i64>() {
                    Value::from(n)
                } else if let Ok(f) = raw.parse::<f64>()
                    && f.is_finite()
                {
                    Value::from(f)
                } else if raw.eq_ignore_ascii_case("true") {
                    Value::Bool(true)
                } else if raw.eq_ignore_ascii_case("false") {
                    Value::Bool(false)
                } else {
                    Value::String(raw.to_owned())
                };
                obj.insert(key, val);
            }
            Value::Object(obj)
        })
        .collect()
}

pub fn parse_rows(input: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut in_quotes = false;
    let mut had_content = false;

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            in_quotes = true;
            had_content = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
            had_content = true;
        } else if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if had_content || !field.is_empty() || !row.is_empty() {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                had_content = false;
            }
        } else {
            field.push(c);
            had_content = true;
        }
    }
    if had_content || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Formats a JSON array of objects as RFC-4180 CSV/TSV.
pub fn format_records(records: &[Value], delimiter: char) -> String {
    let mut headers: Vec<String> = Vec::new();
    for item in records {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if !headers.contains(k) {
                    headers.push(k.clone());
                }
            }
        }
    }
    if headers.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let write_row = |out: &mut String, cols: &[String]| {
        for (i, col) in cols.iter().enumerate() {
            if i > 0 {
                out.push(delimiter);
            }
            let needs_quote = col.contains(delimiter)
                || col.contains('"')
                || col.contains('\n')
                || col.contains('\r');
            if needs_quote {
                out.push('"');
                for ch in col.chars() {
                    if ch == '"' {
                        out.push('"');
                    }
                    out.push(ch);
                }
                out.push('"');
            } else {
                out.push_str(col);
            }
        }
        out.push('\n');
    };
    write_row(&mut out, &headers);
    for item in records {
        let cols: Vec<String> = headers
            .iter()
            .map(|h| match item.as_object().and_then(|o| o.get(h)) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            })
            .collect();
        write_row(&mut out, &cols);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_rfc4180_csv_and_tsv() {
        let input = "name,note,count\n\"Alice, A.\",\"said \"\"hi\"\"\",3\nBob,ok,7\n";
        let records = parse_records(input, ',');
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["name"], "Alice, A.");
        assert_eq!(records[0]["note"], "said \"hi\"");
        assert_eq!(records[0]["count"], 3);
        let formatted = format_records(&records, ',');
        let reparsed = parse_records(&formatted, ',');
        assert_eq!(reparsed, records);

        let tsv = "a\tb\n1\t2\n";
        let tsv_records = parse_records(tsv, '\t');
        assert_eq!(tsv_records[0]["a"], 1);
        assert_eq!(tsv_records[0]["b"], 2);
    }
}
