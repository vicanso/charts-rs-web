pub mod presets;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::HttpError;

const MAX_TEMPLATE_DEPTH: usize = 64;
pub const MAX_EACH_ITERATIONS: usize = 1_000;
const MAX_TOTAL_EACH_ITERATIONS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateKind {
    ChartJson,
    Markdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TemplateSpec {
    ChartJson(Value),
    Markdown(String),
}

fn template_error(message: impl Into<String>, code: &'static str) -> HttpError {
    HttpError {
        message: message.into(),
        category: "template".to_string(),
        code: code.to_string(),
        status: 400,
        extra: None,
    }
}

fn missing_var_error(path: &str) -> HttpError {
    template_error(
        format!("missing required template variable `{path}`"),
        "missing_template_var",
    )
}

/// Resolve a dot/index path like `"user.name"`, `"series.0.data"`, or `"rows[1].score"` inside `root`.
pub fn resolve_path<'a>(root: &'a Value, raw_path: &str) -> Option<&'a Value> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "." || trimmed == "this" {
        return Some(root);
    }

    let mut cur = root;
    for raw_seg in trimmed.split('.') {
        if raw_seg.is_empty() {
            return None;
        }
        // Support optional bracket indices such as `rows[0]` or `[0]`.
        if let Some(bracket_pos) = raw_seg.find('[') {
            let head = &raw_seg[..bracket_pos];
            if !head.is_empty() {
                cur = cur.as_object()?.get(head)?;
            }
            let mut rest = &raw_seg[bracket_pos..];
            while !rest.is_empty() {
                let inner = rest.strip_prefix('[')?;
                let close = inner.find(']')?;
                let idx_str = inner[..close].trim();
                let idx: usize = idx_str.parse().ok()?;
                cur = cur.as_array()?.get(idx)?;
                rest = &inner[close + 1..];
            }
        } else {
            cur = match cur {
                Value::Object(map) => map.get(raw_seg)?,
                Value::Array(arr) => {
                    let idx: usize = raw_seg.parse().ok()?;
                    arr.get(idx)?
                }
                _ => return None,
            };
        }
    }
    Some(cur)
}

fn resolve_in_scopes<'a>(scopes: &[&'a Value], raw_path: &str) -> Option<&'a Value> {
    let trimmed = raw_path.trim();
    if trimmed == "." || trimmed == "this" {
        return scopes.last().copied();
    }
    if let Some(root_path) = trimmed.strip_prefix("@root.") {
        return scopes
            .first()
            .and_then(|root| resolve_path(root, root_path));
    }
    for scope in scopes.iter().rev() {
        if let Some(found) = resolve_path(scope, trimmed) {
            return Some(found);
        }
    }
    None
}

fn format_scalar_value(val: &Value, path: &str) -> Result<String, HttpError> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(if *b { "true" } else { "false" }.to_string()),
        Value::Null => Err(missing_var_error(path)),
        Value::Array(_) | Value::Object(_) => Err(template_error(
            format!(
                "variable `{path}` is not a scalar; use {{\"$var\": \"{path}\"}} or {{{{$json:{path}}}}} instead"
            ),
            "invalid_template_var",
        )),
    }
}

/// Bind `{{path.to.scalar}}` interpolations inside an already-decoded string value.
fn bind_chart_string(raw: &str, data: &Value) -> Result<String, HttpError> {
    if !raw.contains("{{") {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut pos = 0usize;
    while let Some(rel_start) = raw[pos..].find("{{") {
        let start = pos + rel_start;
        out.push_str(&raw[pos..start]);
        let after_open = start + 2;
        let Some(rel_end) = raw[after_open..].find("}}") else {
            return Err(template_error(
                "unclosed `{{` placeholder in template string",
                "invalid_template",
            ));
        };
        let end = after_open + rel_end;
        let path = raw[after_open..end].trim();
        if path.is_empty() {
            return Err(template_error(
                "empty `{{}}` placeholder in template string",
                "invalid_template",
            ));
        }
        let val = resolve_path(data, path).ok_or_else(|| missing_var_error(path))?;
        out.push_str(&format_scalar_value(val, path)?);
        pos = end + 2;
    }
    out.push_str(&raw[pos..]);
    Ok(out)
}

fn bind_chart_node(node: &Value, data: &Value, depth: usize) -> Result<Value, HttpError> {
    if depth > MAX_TEMPLATE_DEPTH {
        return Err(template_error(
            format!("template nesting depth exceeds limit ({MAX_TEMPLATE_DEPTH})"),
            "template_depth_exceeded",
        ));
    }

    match node {
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(node.clone()),
        Value::String(s) => Ok(Value::String(bind_chart_string(s, data)?)),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(bind_chart_node(item, data, depth + 1)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            if let Some(var_node) = map.get("$var") {
                if map.keys().any(|k| k != "$var" && k != "default") {
                    return Err(template_error(
                        "`$var` binding object may only contain `$var` and optional `default` keys",
                        "invalid_template_var",
                    ));
                }
                let path = var_node
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        template_error(
                            "`$var` must be a non-empty variable path string",
                            "invalid_template_var",
                        )
                    })?;
                if let Some(found) = resolve_path(data, path) {
                    if *found == Value::Null
                        && let Some(default_val) = map.get("default")
                    {
                        return bind_chart_node(default_val, data, depth + 1);
                    }
                    return Ok(found.clone());
                }
                if let Some(default_val) = map.get("default") {
                    return bind_chart_node(default_val, data, depth + 1);
                }
                return Err(missing_var_error(path));
            }

            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                let bound_key = if k.contains("{{") {
                    bind_chart_string(k, data)?
                } else {
                    k.clone()
                };
                out.insert(bound_key, bind_chart_node(v, data, depth + 1)?);
            }
            Ok(Value::Object(out))
        }
    }
}

/// Bind a structured Chart JSON template against `data` without string-concatenation JSON corruption.
pub fn bind_chart_template(template: &Value, data: &Value) -> Result<Value, HttpError> {
    if !template.is_object() {
        return Err(template_error(
            "chart JSON template must be a JSON object",
            "invalid_template",
        ));
    }
    bind_chart_node(template, data, 0)
}

fn find_matching_each_end(input: &str, mut pos: usize) -> Result<(usize, usize), HttpError> {
    let mut depth = 1usize;
    while let Some(rel_start) = input[pos..].find("{{") {
        let tag_start = pos + rel_start;
        let after_open = tag_start + 2;
        let Some(rel_end) = input[after_open..].find("}}") else {
            return Err(template_error(
                "unclosed `{{` inside `{{#each}}` block",
                "invalid_template",
            ));
        };
        let tag_end = after_open + rel_end;
        let tag = input[after_open..tag_end].trim();
        let after_close = tag_end + 2;
        if tag == "#each" || tag.starts_with("#each ") {
            depth += 1;
        } else if tag == "/each" {
            depth -= 1;
            if depth == 0 {
                return Ok((tag_start, after_close));
            }
        }
        pos = after_close;
    }
    Err(template_error(
        "unclosed `{{#each ...}}` block (missing `{{/each}}`)",
        "invalid_template",
    ))
}

fn is_only_horiz_ws(s: &str) -> bool {
    s.bytes().all(|b| b == b' ' || b == b'\t')
}

fn line_prefix_range(s: &str, tag_start: usize) -> Option<usize> {
    let line_start = s[..tag_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
    is_only_horiz_ws(&s[line_start..tag_start]).then_some(line_start)
}

fn trailing_line_end(s: &str, after_tag: usize) -> Option<usize> {
    let rest = &s[after_tag..];
    let mut offset = 0usize;
    while let Some(b) = rest.as_bytes().get(offset).copied() {
        if b == b' ' || b == b'\t' {
            offset += 1;
        } else if b == b'\r' {
            if rest.as_bytes().get(offset + 1) == Some(&b'\n') {
                return Some(after_tag + offset + 2);
            }
            return None;
        } else if b == b'\n' {
            return Some(after_tag + offset + 1);
        } else {
            return None;
        }
    }
    Some(s.len())
}

fn eval_markdown_segment(
    input: &str,
    scopes: &mut Vec<&Value>,
    loop_index: Option<usize>,
    depth: usize,
    total_iters: &mut usize,
) -> Result<String, HttpError> {
    if depth > MAX_TEMPLATE_DEPTH {
        return Err(template_error(
            format!("markdown template nesting depth exceeds limit ({MAX_TEMPLATE_DEPTH})"),
            "template_depth_exceeded",
        ));
    }

    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;

    while let Some(rel_start) = input[pos..].find("{{") {
        let tag_start = pos + rel_start;
        let after_open = tag_start + 2;
        let Some(rel_end) = input[after_open..].find("}}") else {
            return Err(template_error(
                "unclosed `{{` placeholder in markdown template",
                "invalid_template",
            ));
        };
        let tag_end = after_open + rel_end;
        let after_close = tag_end + 2;
        let tag = input[after_open..tag_end].trim();
        if tag.is_empty() {
            return Err(template_error(
                "empty `{{}}` placeholder in markdown template",
                "invalid_template",
            ));
        }

        if tag == "#each" || tag.starts_with("#each ") {
            let path = tag.strip_prefix("#each").unwrap_or("").trim();
            if path.is_empty() {
                return Err(template_error(
                    "`{{#each ...}}` requires a non-empty array path",
                    "invalid_template",
                ));
            }
            let (end_tag_start, end_tag_after) = find_matching_each_end(input, after_close)?;

            // Strip standalone line wrapper for clean CommonMark table/list blocks.
            let (prefix_end, body_start) = match (
                line_prefix_range(input, tag_start),
                trailing_line_end(input, after_close),
            ) {
                (Some(line_start), Some(line_end)) if line_start >= pos => (line_start, line_end),
                _ => (tag_start, after_close),
            };
            out.push_str(&input[pos..prefix_end]);

            let (body_end, next_pos) = match (
                line_prefix_range(input, end_tag_start),
                trailing_line_end(input, end_tag_after),
            ) {
                (Some(line_start), Some(line_end)) if line_start >= body_start => {
                    (line_start, line_end)
                }
                _ => (end_tag_start, end_tag_after),
            };
            let body = &input[body_start..body_end];

            let arr_val = resolve_in_scopes(scopes, path).ok_or_else(|| missing_var_error(path))?;
            let items = arr_val.as_array().ok_or_else(|| {
                template_error(
                    format!("`#each` target `{path}` must be a JSON array"),
                    "invalid_template_var",
                )
            })?;
            if items.len() > MAX_EACH_ITERATIONS {
                return Err(template_error(
                    format!(
                        "`#each` block `{path}` has {} items, exceeding limit ({MAX_EACH_ITERATIONS})",
                        items.len()
                    ),
                    "template_limit_exceeded",
                ));
            }

            for (idx, item) in items.iter().enumerate() {
                *total_iters += 1;
                if *total_iters > MAX_TOTAL_EACH_ITERATIONS {
                    return Err(template_error(
                        format!(
                            "total `#each` iterations exceed limit ({MAX_TOTAL_EACH_ITERATIONS})"
                        ),
                        "template_limit_exceeded",
                    ));
                }
                scopes.push(item);
                let rendered_item =
                    eval_markdown_segment(body, scopes, Some(idx), depth + 1, total_iters)?;
                scopes.pop();
                out.push_str(&rendered_item);
            }

            pos = next_pos;
            continue;
        }

        out.push_str(&input[pos..tag_start]);

        if tag == "/each" {
            return Err(template_error(
                "unexpected `{{/each}}` without matching `{{#each ...}}`",
                "invalid_template",
            ));
        } else if let Some(json_path) = tag.strip_prefix("$json:") {
            let path = json_path.trim();
            if path.is_empty() {
                return Err(template_error(
                    "`{{$json:...}}` requires a non-empty variable path",
                    "invalid_template",
                ));
            }
            let val = resolve_in_scopes(scopes, path).ok_or_else(|| missing_var_error(path))?;
            let serialized = serde_json::to_string(val).map_err(|e| {
                template_error(
                    format!("failed to serialize variable `{path}` as JSON: {e}"),
                    "invalid_template_var",
                )
            })?;
            out.push_str(&serialized);
        } else if tag == "@index" {
            let idx = loop_index.ok_or_else(|| {
                template_error(
                    "`{{@index}}` may only be used inside an `{{#each}}` block",
                    "invalid_template",
                )
            })?;
            out.push_str(&idx.to_string());
        } else {
            let val = resolve_in_scopes(scopes, tag).ok_or_else(|| missing_var_error(tag))?;
            out.push_str(&format_scalar_value(val, tag)?);
        }

        pos = after_close;
    }

    out.push_str(&input[pos..]);
    Ok(out)
}

/// Bind a Markdown report template against `data`, supporting `{{var}}`, `{{$json:path}}`,
/// and bounded `{{#each rows}}...{{/each}}` blocks.
pub fn bind_markdown_template(template: &str, data: &Value) -> Result<String, HttpError> {
    let mut scopes = vec![data];
    let mut total_iters = 0usize;
    eval_markdown_segment(template, &mut scopes, None, 0, &mut total_iters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chart_template_binding_preserves_types_and_escapes_special_chars() {
        let template = json!({
            "type": "bar",
            "title_text": "Report: {{meta.title}}",
            "sub_title_text": { "$var": "meta.subtitle", "default": "Default Sub" },
            "legend_show": { "$var": "flags.show_legend" },
            "x_axis_data": { "$var": "labels" },
            "series_list": [
                {
                    "name": "{{series_info.0.name}}",
                    "data": { "$var": "series_info.0.points" }
                }
            ]
        });

        let data = json!({
            "meta": {
                "title": "Q1 \"Alpha\" \n \\ 中文测试"
            },
            "flags": { "show_legend": false },
            "labels": ["Mon \"A\"", "Tue\nB", "Wed\\C"],
            "series_info": [
                { "name": "Ops \"Latency\"", "points": [12, 34, 56] }
            ]
        });

        let bound = bind_chart_template(&template, &data).unwrap();
        // Verify valid serialized JSON roundtrip even with quotes, newlines, backslashes, CJK.
        let json_str = serde_json::to_string(&bound).unwrap();
        let reparsed: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(
            reparsed["title_text"],
            "Report: Q1 \"Alpha\" \n \\ 中文测试"
        );
        assert_eq!(reparsed["sub_title_text"], "Default Sub");
        assert_eq!(reparsed["legend_show"], false);
        assert_eq!(
            reparsed["x_axis_data"],
            json!(["Mon \"A\"", "Tue\nB", "Wed\\C"])
        );
        assert_eq!(reparsed["series_list"][0]["name"], "Ops \"Latency\"");
        assert_eq!(reparsed["series_list"][0]["data"], json!([12, 34, 56]));
    }

    #[test]
    fn chart_template_binding_rejects_missing_required_variable() {
        let template = json!({
            "type": "bar",
            "title_text": "{{missing_title}}"
        });
        let err = bind_chart_template(&template, &json!({})).unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "missing_template_var");

        let obj_var = json!({
            "type": "bar",
            "x_axis_data": { "$var": "missing_labels" }
        });
        let err2 = bind_chart_template(&obj_var, &json!({})).unwrap_err();
        assert_eq!(err2.status, 400);
        assert_eq!(err2.code, "missing_template_var");
    }

    #[test]
    fn markdown_template_binding_handles_scalars_json_blocks_and_each_limits() {
        let tpl = r#"# {{title}}

Summary for {{region}} ({{count}} services).

```bar
{"type":"bar","title_text":{{$json:chart.title}},"x_axis_data":{{$json:chart.x}},"series_list":{{$json:chart.series}}}
```

| # | Service | Latency |
| --- | --- | ---: |
{{#each rows}}
| {{@index}} | {{name}} ({{@root.region}}) | {{p99}} ms |
{{/each}}
Done."#;

        let data = json!({
            "title": "Weekly \"Health\" Report",
            "region": "ap-east",
            "count": 2,
            "chart": {
                "title": "P99 \"API\"\nLatency",
                "x": ["auth", "render"],
                "series": [{"name": "ms", "data": [18, 44]}]
            },
            "rows": [
                {"name": "auth", "p99": 18},
                {"name": "render", "p99": 44}
            ]
        });

        let bound = bind_markdown_template(tpl, &data).unwrap();
        assert!(bound.contains("# Weekly \"Health\" Report"));
        assert!(bound.contains("Summary for ap-east (2 services)."));
        assert!(bound.contains("{\"type\":\"bar\",\"title_text\":\"P99 \\\"API\\\"\\nLatency\",\"x_axis_data\":[\"auth\",\"render\"],\"series_list\":[{\"data\":[18,44],\"name\":\"ms\"}]}"));
        assert!(
            bound.contains(
                "| 0 | auth (ap-east) | 18 ms |\n| 1 | render (ap-east) | 44 ms |\nDone."
            )
        );

        // Missing var inside markdown fails cleanly.
        let missing_err = bind_markdown_template("# {{missing}}", &json!({})).unwrap_err();
        assert_eq!(missing_err.code, "missing_template_var");

        // Iteration limit > MAX_EACH_ITERATIONS fails cleanly.
        let big_rows: Vec<i32> = (0..(MAX_EACH_ITERATIONS as i32 + 1)).collect();
        let over_err = bind_markdown_template(
            "{{#each items}}{{this}},{{/each}}",
            &json!({ "items": big_rows }),
        )
        .unwrap_err();
        assert_eq!(over_err.code, "template_limit_exceeded");
    }
}
