use crate::controller::normalize_chart_type;
use crate::error::HttpError;

pub const MAX_REPORT_MARKDOWN_BYTES: usize = 256 * 1024;
pub const MAX_REPORT_BLOCKS: usize = 256;
pub const MAX_REPORT_CHARTS: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSpan {
    Text(String),
    Bold(String),
    Italic(String),
    Code(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Important,
    Warning,
    Tip,
    Caution,
}

impl AlertKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Tip => "TIP",
            Self::Caution => "CAUTION",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "[!NOTE]" => Some(Self::Note),
            "[!IMPORTANT]" => Some(Self::Important),
            "[!WARNING]" => Some(Self::Warning),
            "[!TIP]" => Some(Self::Tip),
            "[!CAUTION]" => Some(Self::Caution),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlign {
    Left,
    Center,
    Right,
}

impl TableAlign {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChartBlockKind {
    ChartJson,
    Diagram(String),
    Source(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportBlock {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
    },
    Paragraph(Vec<InlineSpan>),
    BulletList(Vec<Vec<InlineSpan>>),
    OrderedList(Vec<Vec<InlineSpan>>),
    Blockquote(Vec<Vec<InlineSpan>>),
    Alert {
        kind: AlertKind,
        lines: Vec<Vec<InlineSpan>>,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        aligns: Vec<TableAlign>,
    },
    CodeBlock {
        lang: Option<String>,
        code: String,
    },
    ChartBlock {
        line: usize,
        kind: ChartBlockKind,
        content: String,
        preferred_type: Option<String>,
    },
    HorizontalRule,
    PageBreak,
}

fn syntax_error(line: usize, message: impl Into<String>) -> HttpError {
    HttpError {
        message: format!("line {line}: {}", message.into()),
        category: "report".to_string(),
        code: "unsupported_report_syntax".to_string(),
        status: 400,
        extra: None,
    }
}

fn limit_error(message: impl Into<String>) -> HttpError {
    HttpError {
        message: message.into(),
        category: "report".to_string(),
        code: "limit_exceeded".to_string(),
        status: 400,
        extra: None,
    }
}

fn is_pagebreak_comment(trimmed: &str) -> bool {
    let Some(inner) = trimmed
        .strip_prefix("<!--")
        .and_then(|s| s.strip_suffix("-->"))
    else {
        return false;
    };
    inner.trim().eq_ignore_ascii_case("pagebreak")
}

fn is_dash_pagebreak(trimmed: &str) -> bool {
    trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-')
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let no_space: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if no_space.len() < 3 {
        return false;
    }
    let first = no_space.chars().next().unwrap_or_default();
    (first == '*' || first == '_') && no_space.chars().all(|c| c == first)
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize, &str)> {
    let ch = trimmed.chars().next().filter(|&c| c == '`' || c == '~')?;
    let len = trimmed.bytes().take_while(|&b| b == ch as u8).count();
    if len < 3 {
        return None;
    }
    let rest = &trimmed[len..];
    if ch == '`' && rest.contains('`') {
        return None;
    }
    Some((ch, len, rest.trim()))
}

fn is_fence_close(trimmed: &str, ch: char, min_len: usize) -> bool {
    let len = trimmed.bytes().take_while(|&b| b == ch as u8).count();
    len >= min_len && trimmed[len..].trim().is_empty()
}

fn is_core_chart_slug(name: &str) -> bool {
    charts_rs::list_chart_types()
        .iter()
        .any(|&ct| ct == name && ct != "mermaid" && ct != "dot")
        || matches!(name, "guage" | "multi_chart")
}

fn classify_fence_info(info: &str) -> Option<(ChartBlockKind, Option<String>)> {
    let lower = info.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let first = tokens[0];

    if matches!(first, "chart" | "charts-rs" | "charts_rs" | "echarts") {
        return Some((ChartBlockKind::ChartJson, None));
    }

    if first == "json" {
        if tokens
            .get(1)
            .is_some_and(|t| matches!(*t, "source" | "diagram" | "mindmap" | "chart"))
        {
            return Some((ChartBlockKind::Source("json".to_string()), None));
        }
        return None;
    }
    if matches!(first, "json:diagram" | "source:json" | "charts_rs:json") {
        return Some((ChartBlockKind::Source("json".to_string()), None));
    }

    let normalized_first = normalize_chart_type(first);
    if let Some(lang) = charts_rs::DiagramLanguage::parse(normalized_first) {
        return Some((ChartBlockKind::Diagram(lang.as_str().to_string()), None));
    }
    if let Some(src_fmt) = charts_rs::SourceFormat::parse(first) {
        return Some((ChartBlockKind::Source(src_fmt.as_str().to_string()), None));
    }
    if is_core_chart_slug(normalized_first) {
        return Some((
            ChartBlockKind::ChartJson,
            Some(normalized_first.to_string()),
        ));
    }

    None
}

fn detect_raw_html_tag(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'<' {
            let rest = &s[i..];
            if rest.starts_with("<!--") {
                return Some("<!--".to_string());
            }
            if let Some(after) = rest.strip_prefix("</") {
                if after
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic())
                {
                    let name: String = after
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
                        .collect();
                    return Some(format!("</{name}>"));
                }
            } else if rest.len() > 1 && bytes[i + 1].is_ascii_alphabetic() {
                let name: String = rest[1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
                    .collect();
                let after_name = &rest[1 + name.len()..];
                if after_name.starts_with('>')
                    || after_name.starts_with("/>")
                    || after_name.starts_with(char::is_whitespace)
                {
                    return Some(format!("<{name}>"));
                }
            }
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

pub fn parse_inline_spans(raw: &str, line_no: usize) -> Result<Vec<InlineSpan>, HttpError> {
    let mut spans = Vec::new();
    let mut text_buf = String::new();
    let mut i = 0usize;

    let flush_text = |buf: &mut String, out: &mut Vec<InlineSpan>| {
        if !buf.is_empty() {
            out.push(InlineSpan::Text(std::mem::take(buf)));
        }
    };

    while i < raw.len() {
        let rest = &raw[i..];
        if let Some(after_esc) = rest.strip_prefix('\\')
            && let Some(ch) = after_esc.chars().next()
            && ch.is_ascii_punctuation()
        {
            text_buf.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }

        if let Some(after_tick) = rest.strip_prefix('`') {
            if let Some(end_tick) = after_tick.find('`') {
                flush_text(&mut text_buf, &mut spans);
                spans.push(InlineSpan::Code(after_tick[..end_tick].to_string()));
                i += 1 + end_tick + 1;
                continue;
            }
            text_buf.push('`');
            i += 1;
            continue;
        }

        if rest.starts_with('<')
            && let Some(tag) = detect_raw_html_tag(rest)
        {
            return Err(syntax_error(
                line_no,
                format!("raw HTML `{tag}` is not allowed outside code blocks"),
            ));
        }

        if let Some(after_bold) = rest.strip_prefix("**")
            && let Some(end_bold) = after_bold.find("**")
            && end_bold > 0
        {
            let inner = &after_bold[..end_bold];
            if let Some(tag) = detect_raw_html_tag(inner) {
                return Err(syntax_error(
                    line_no,
                    format!("raw HTML `{tag}` is not allowed outside code blocks"),
                ));
            }
            flush_text(&mut text_buf, &mut spans);
            spans.push(InlineSpan::Bold(inner.to_string()));
            i += 2 + end_bold + 2;
            continue;
        }

        if let Some(after_bold) = rest.strip_prefix("__")
            && let Some(end_bold) = after_bold.find("__")
            && end_bold > 0
        {
            let inner = &after_bold[..end_bold];
            if let Some(tag) = detect_raw_html_tag(inner) {
                return Err(syntax_error(
                    line_no,
                    format!("raw HTML `{tag}` is not allowed outside code blocks"),
                ));
            }
            flush_text(&mut text_buf, &mut spans);
            spans.push(InlineSpan::Bold(inner.to_string()));
            i += 2 + end_bold + 2;
            continue;
        }

        if let Some(after_em) = rest.strip_prefix('*')
            && !after_em.starts_with('*')
            && !after_em.starts_with(char::is_whitespace)
            && let Some(end_em) = after_em.find('*')
            && end_em > 0
        {
            let inner = &after_em[..end_em];
            if let Some(tag) = detect_raw_html_tag(inner) {
                return Err(syntax_error(
                    line_no,
                    format!("raw HTML `{tag}` is not allowed outside code blocks"),
                ));
            }
            flush_text(&mut text_buf, &mut spans);
            spans.push(InlineSpan::Italic(inner.to_string()));
            i += 1 + end_em + 1;
            continue;
        }

        let prev_alnum = i > 0
            && raw[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        if !prev_alnum
            && let Some(after_em) = rest.strip_prefix('_')
            && !after_em.starts_with('_')
            && !after_em.starts_with(char::is_whitespace)
            && let Some(end_em) = after_em.find('_')
            && end_em > 0
        {
            let after_close_alnum = after_em[end_em + 1..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
            if !after_close_alnum {
                let inner = &after_em[..end_em];
                if let Some(tag) = detect_raw_html_tag(inner) {
                    return Err(syntax_error(
                        line_no,
                        format!("raw HTML `{tag}` is not allowed outside code blocks"),
                    ));
                }
                flush_text(&mut text_buf, &mut spans);
                spans.push(InlineSpan::Italic(inner.to_string()));
                i += 1 + end_em + 1;
                continue;
            }
        }

        let ch = rest.chars().next().unwrap_or_default();
        text_buf.push(ch);
        i += ch.len_utf8();
    }

    flush_text(&mut text_buf, &mut spans);
    if spans.is_empty() {
        spans.push(InlineSpan::Text(String::new()));
    }
    Ok(spans)
}

pub fn spans_to_plain_text(spans: &[InlineSpan]) -> String {
    let mut out = String::new();
    for s in spans {
        match s {
            InlineSpan::Text(t)
            | InlineSpan::Bold(t)
            | InlineSpan::Italic(t)
            | InlineSpan::Code(t) => out.push_str(t),
        }
    }
    out
}

fn split_pipe_cells(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    if let Some(s) = trimmed.strip_prefix('|') {
        trimmed = s;
    }
    if let Some(s) = trimmed.strip_suffix('|')
        && !s.ends_with('\\')
    {
        trimmed = s;
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    if !line.contains('|') {
        return None;
    }
    let cells = split_pipe_cells(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let trimmed = cell.trim();
        let left_colon = trimmed.starts_with(':');
        let right_colon = trimmed.ends_with(':');
        let dashes = trimmed.trim_start_matches(':').trim_end_matches(':').trim();
        if dashes.len() < 2 || !dashes.bytes().all(|b| b == b'-') {
            return None;
        }
        aligns.push(match (left_colon, right_colon) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Left,
        });
    }
    Some(aligns)
}

fn parse_heading(trimmed: &str, line_no: usize) -> Result<Option<(u8, String)>, HttpError> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 {
        return Ok(None);
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return Ok(None);
    }
    if hashes > 3 {
        return Err(syntax_error(
            line_no,
            format!(
                "heading level H{hashes} is unsupported; Markdown reports allow H1 (`#`), H2 (`##`), and H3 (`###`)"
            ),
        ));
    }
    let text = rest.trim().trim_end_matches('#').trim().to_string();
    Ok(Some((hashes as u8, text)))
}

fn parse_bullet_line(trimmed: &str) -> Option<&str> {
    if is_horizontal_rule(trimmed) {
        return None;
    }
    let first = trimmed.chars().next()?;
    if first != '-' && first != '*' {
        return None;
    }
    let rest = &trimmed[1..];
    if rest.starts_with(' ') || rest.starts_with('\t') {
        Some(rest.trim_start())
    } else {
        None
    }
}

fn parse_ordered_line(trimmed: &str) -> Option<&str> {
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let after_digits = &trimmed[digits_len..];
    let after_dot = after_digits.strip_prefix('.')?;
    if after_dot.starts_with(' ') || after_dot.starts_with('\t') {
        Some(after_dot.trim_start())
    } else {
        None
    }
}

fn push_block(
    blocks: &mut Vec<ReportBlock>,
    chart_count: &mut usize,
    block: ReportBlock,
) -> Result<(), HttpError> {
    if blocks.len() >= MAX_REPORT_BLOCKS {
        return Err(limit_error(format!(
            "Markdown report exceeds max blocks ({MAX_REPORT_BLOCKS})"
        )));
    }
    if matches!(block, ReportBlock::ChartBlock { .. }) {
        *chart_count += 1;
        if *chart_count > MAX_REPORT_CHARTS {
            return Err(limit_error(format!(
                "Markdown report exceeds max embedded charts ({MAX_REPORT_CHARTS})"
            )));
        }
    }
    blocks.push(block);
    Ok(())
}

pub fn parse_report_markdown(markdown: &str) -> Result<Vec<ReportBlock>, HttpError> {
    if markdown.len() > MAX_REPORT_MARKDOWN_BYTES {
        return Err(limit_error(format!(
            "Markdown payload ({} bytes) exceeds max report bytes ({MAX_REPORT_MARKDOWN_BYTES})",
            markdown.len()
        )));
    }

    let lines: Vec<&str> = markdown.lines().collect();
    let mut blocks = Vec::new();
    let mut chart_count = 0usize;
    let mut idx = 0usize;

    while idx < lines.len() {
        let line_no = idx + 1;
        let line = lines[idx];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            idx += 1;
            continue;
        }

        // 1. Explicit page break (`<!-- pagebreak -->` or standalone `---`)
        if is_pagebreak_comment(trimmed) || is_dash_pagebreak(trimmed) {
            push_block(&mut blocks, &mut chart_count, ReportBlock::PageBreak)?;
            idx += 1;
            continue;
        }

        // 2. Horizontal rule (`***` or `___`)
        if is_horizontal_rule(trimmed) {
            push_block(&mut blocks, &mut chart_count, ReportBlock::HorizontalRule)?;
            idx += 1;
            continue;
        }

        // 3. Fenced block (chart / diagram / source / plain code)
        if let Some((fence_ch, min_len, info)) = parse_fence_open(trimmed) {
            let start_line = line_no;
            let info_owned = info.to_string();
            idx += 1;
            let mut body_lines = Vec::new();
            let mut closed = false;
            while idx < lines.len() {
                if is_fence_close(lines[idx].trim(), fence_ch, min_len) {
                    closed = true;
                    idx += 1;
                    break;
                }
                body_lines.push(lines[idx]);
                idx += 1;
            }
            if !closed {
                return Err(syntax_error(
                    start_line,
                    "unclosed fenced code or chart block",
                ));
            }
            let content = body_lines.join("\n");
            let block = if let Some((kind, preferred_type)) = classify_fence_info(&info_owned) {
                ReportBlock::ChartBlock {
                    line: start_line,
                    kind,
                    content,
                    preferred_type,
                }
            } else {
                let lang = info_owned
                    .split_whitespace()
                    .next()
                    .map(str::to_string)
                    .filter(|s| !s.is_empty());
                ReportBlock::CodeBlock {
                    lang,
                    code: content,
                }
            };
            push_block(&mut blocks, &mut chart_count, block)?;
            continue;
        }

        // 4. Reject raw HTML block lines explicitly
        if trimmed.starts_with('<') {
            let tag = detect_raw_html_tag(trimmed).unwrap_or_else(|| "<html".to_string());
            return Err(syntax_error(
                line_no,
                format!("raw HTML `{tag}` is not allowed in Markdown reports"),
            ));
        }

        // 5. Headings (H1 - H3)
        if let Some((level, heading_text)) = parse_heading(trimmed, line_no)? {
            let spans = parse_inline_spans(&heading_text, line_no)?;
            push_block(
                &mut blocks,
                &mut chart_count,
                ReportBlock::Heading { level, spans },
            )?;
            idx += 1;
            continue;
        }

        // 6. Blockquote & GitHub Alerts (`> [!NOTE]`, `> [!WARNING]`, ...)
        if trimmed.starts_with('>') {
            let mut quote_lines: Vec<(usize, String)> = Vec::new();
            while idx < lines.len() {
                let q_trimmed = lines[idx].trim();
                if let Some(after_gt) = q_trimmed.strip_prefix('>') {
                    quote_lines.push((idx + 1, after_gt.trim_start().to_string()));
                    idx += 1;
                } else {
                    break;
                }
            }
            let block = if let Some((_, first_text)) = quote_lines.first()
                && let Some(alert_kind) = AlertKind::parse(first_text)
            {
                let mut parsed_lines = Vec::new();
                for (ln, txt) in quote_lines.into_iter().skip(1) {
                    if !txt.is_empty() {
                        parsed_lines.push(parse_inline_spans(&txt, ln)?);
                    }
                }
                ReportBlock::Alert {
                    kind: alert_kind,
                    lines: parsed_lines,
                }
            } else {
                let mut parsed_lines = Vec::new();
                for (ln, txt) in quote_lines {
                    if !txt.is_empty() {
                        parsed_lines.push(parse_inline_spans(&txt, ln)?);
                    }
                }
                ReportBlock::Blockquote(parsed_lines)
            };
            push_block(&mut blocks, &mut chart_count, block)?;
            continue;
        }

        // 7. GFM Pipe Table
        if line.contains('|')
            && idx + 1 < lines.len()
            && let Some(aligns) = parse_table_separator(lines[idx + 1])
        {
            let header_raw = split_pipe_cells(line);
            let col_count = header_raw.len().max(aligns.len()).max(1);
            let mut headers = Vec::with_capacity(col_count);
            for cell in &header_raw {
                let spans = parse_inline_spans(cell, line_no)?;
                headers.push(spans_to_plain_text(&spans));
            }
            while headers.len() < col_count {
                headers.push(String::new());
            }
            let mut norm_aligns = aligns;
            while norm_aligns.len() < col_count {
                norm_aligns.push(TableAlign::Left);
            }
            idx += 2;

            let mut rows = Vec::new();
            while idx < lines.len() {
                let row_line = lines[idx];
                let row_trimmed = row_line.trim();
                if row_trimmed.is_empty()
                    || !row_line.contains('|')
                    || parse_fence_open(row_trimmed).is_some()
                    || is_dash_pagebreak(row_trimmed)
                    || is_horizontal_rule(row_trimmed)
                {
                    break;
                }
                let row_raw = split_pipe_cells(row_line);
                let mut row_cells = Vec::with_capacity(col_count);
                for cell in &row_raw {
                    let spans = parse_inline_spans(cell, idx + 1)?;
                    row_cells.push(spans_to_plain_text(&spans));
                }
                row_cells.truncate(col_count);
                while row_cells.len() < col_count {
                    row_cells.push(String::new());
                }
                rows.push(row_cells);
                idx += 1;
            }
            push_block(
                &mut blocks,
                &mut chart_count,
                ReportBlock::Table {
                    headers,
                    rows,
                    aligns: norm_aligns,
                },
            )?;
            continue;
        }

        // 8. Bullet List
        if parse_bullet_line(trimmed).is_some() {
            let mut items = Vec::new();
            while idx < lines.len() {
                let t = lines[idx].trim();
                if let Some(item_text) = parse_bullet_line(t) {
                    items.push(parse_inline_spans(item_text, idx + 1)?);
                    idx += 1;
                } else {
                    break;
                }
            }
            push_block(
                &mut blocks,
                &mut chart_count,
                ReportBlock::BulletList(items),
            )?;
            continue;
        }

        // 9. Ordered List
        if parse_ordered_line(trimmed).is_some() {
            let mut items = Vec::new();
            while idx < lines.len() {
                let t = lines[idx].trim();
                if let Some(item_text) = parse_ordered_line(t) {
                    items.push(parse_inline_spans(item_text, idx + 1)?);
                    idx += 1;
                } else {
                    break;
                }
            }
            push_block(
                &mut blocks,
                &mut chart_count,
                ReportBlock::OrderedList(items),
            )?;
            continue;
        }

        // 10. Paragraph (collect contiguous non-empty lines until block boundary)
        let mut para_parts: Vec<(usize, &str)> = Vec::new();
        while idx < lines.len() {
            let cur_line = lines[idx];
            let cur_trimmed = cur_line.trim();
            if cur_trimmed.is_empty()
                || is_pagebreak_comment(cur_trimmed)
                || is_dash_pagebreak(cur_trimmed)
                || is_horizontal_rule(cur_trimmed)
                || parse_fence_open(cur_trimmed).is_some()
                || cur_trimmed.starts_with('<')
                || parse_heading(cur_trimmed, idx + 1)?.is_some()
                || cur_trimmed.starts_with('>')
                || parse_bullet_line(cur_trimmed).is_some()
                || parse_ordered_line(cur_trimmed).is_some()
                || (cur_line.contains('|')
                    && idx + 1 < lines.len()
                    && parse_table_separator(lines[idx + 1]).is_some())
            {
                break;
            }
            para_parts.push((idx + 1, cur_trimmed));
            idx += 1;
        }

        let mut merged_spans = Vec::new();
        for (p_idx, (ln, txt)) in para_parts.into_iter().enumerate() {
            if p_idx > 0 {
                merged_spans.push(InlineSpan::Text(" ".to_string()));
            }
            merged_spans.extend(parse_inline_spans(txt, ln)?);
        }
        push_block(
            &mut blocks,
            &mut chart_count,
            ReportBlock::Paragraph(merged_spans),
        )?;
    }

    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_accepts_constrained_subset_and_rejects_raw_html_with_line_numbers() {
        let md = r#"# Main Title

Summary **bold**, *italic*, `code`, and P99 < 50ms check.

> [!WARNING]
> Latency spike detected.

- Alpha
- Beta

| Service | Latency |
| --- | ---: |
| api | 12ms |

***

```chart
{"type":"bar","x_axis_data":["A"],"series_list":[{"name":"S","data":[1]}]}
```

---

## Second Page

```mermaid
flowchart LR
  A --> B
```
"#;
        let blocks = parse_report_markdown(md).unwrap();
        assert!(matches!(blocks[0], ReportBlock::Heading { level: 1, .. }));
        assert!(blocks.iter().any(|b| matches!(b, ReportBlock::PageBreak)));
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, ReportBlock::HorizontalRule))
        );
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, ReportBlock::Table { .. }))
        );
        assert!(blocks.iter().any(|b| matches!(
            b,
            ReportBlock::Alert {
                kind: AlertKind::Warning,
                ..
            }
        )));

        let bad_html = "# Title\n\nLine 3 ok\n<script>alert(1)</script>\n";
        let err = parse_report_markdown(bad_html).unwrap_err();
        assert_eq!(err.code, "unsupported_report_syntax");
        assert!(err.message.contains("line 4"), "got: {}", err.message);

        let inline_html = "# Title\nHello <div class=\"x\">bad</div>";
        let err2 = parse_report_markdown(inline_html).unwrap_err();
        assert_eq!(err2.code, "unsupported_report_syntax");
        assert!(err2.message.contains("line 2"), "got: {}", err2.message);

        let h4_err = parse_report_markdown("#### Deep Heading").unwrap_err();
        assert_eq!(h4_err.code, "unsupported_report_syntax");
        assert!(h4_err.message.contains("line 1"));
    }

    #[test]
    fn parser_enforces_max_charts_limit() {
        let mut md = String::from("# Many Charts\n\n");
        for i in 0..=MAX_REPORT_CHARTS {
            md.push_str(&format!(
                "```mermaid\nflowchart LR\n  A{i} --> B{i}\n```\n\n"
            ));
        }
        let err = parse_report_markdown(&md).unwrap_err();
        assert_eq!(err.code, "limit_exceeded");
    }
}
