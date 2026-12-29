use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fmt::Write as _;

use crate::config::must_new_render_limits;
use crate::examples;
use crate::maps;
use crate::mcp::{
    CHART_SELECTION_GUIDE, CHART_SELECTION_PRINCIPLE, COMMON_ENHANCEMENTS_NOTE,
    DISAMBIGUATION_RULES, cjk_font_hint, loaded_fonts, sorted_themes,
};

fn md_cell(raw: &str) -> String {
    raw.replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', " ")
        .trim()
        .to_string()
}

fn schema_type_summary(prop: &Value) -> String {
    if let Some(vals) = prop.get("enum").and_then(|v| v.as_array()) {
        let joined: Vec<String> = vals
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| format!("`\"{s}\"`"))
            .collect();
        if !joined.is_empty() {
            return joined.join(" \\| ");
        }
    }
    if let Some(variants) = prop
        .get("anyOf")
        .or_else(|| prop.get("oneOf"))
        .and_then(|v| v.as_array())
    {
        let parts: Vec<String> = variants
            .iter()
            .map(schema_type_summary)
            .filter(|s| !s.is_empty())
            .collect();
        if !parts.is_empty() {
            return parts.join(" \\| ");
        }
    }
    if let Some(ty) = prop.get("type").and_then(|v| v.as_str()) {
        if ty == "array" {
            if let Some(prefix) = prop.get("prefixItems").and_then(|v| v.as_array()) {
                let tuple: Vec<String> = prefix.iter().map(schema_type_summary).collect();
                return format!("[{}]", tuple.join(", "));
            }
            if let Some(items) = prop.get("items") {
                if items.is_object() {
                    return format!("{}[]", schema_type_summary(items));
                }
                if let Some(arr) = items.as_array() {
                    let tuple: Vec<String> = arr.iter().map(schema_type_summary).collect();
                    return format!("[{}]", tuple.join(", "));
                }
            }
        }
        return ty.to_string();
    }
    if let Some(c) = prop.get("const").and_then(|v| v.as_str()) {
        return format!("`\"{c}\"`");
    }
    "any".to_string()
}

fn render_object_tables(
    heading_prefix: &str,
    props: &Map<String, Value>,
    skip_keys: Option<&HashSet<String>>,
    depth: usize,
    out: &mut String,
) -> usize {
    let mut keys: Vec<&String> = props
        .keys()
        .filter(|k| skip_keys.is_none_or(|skip| !skip.contains(*k)))
        .collect();
    keys.sort();
    if keys.is_empty() {
        return 0;
    }

    let mut nested: Vec<(String, &Map<String, Value>)> = Vec::new();
    out.push_str("| Key | Type | Default | Description |\n|---|---|---|---|\n");
    for key in &keys {
        let prop = &props[*key];
        let ty = schema_type_summary(prop);
        let default = match prop.get("default") {
            Some(v) if !v.is_null() => format!("`{v}`"),
            _ => String::new(),
        };
        let desc = prop
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} |",
            md_cell(key),
            md_cell(&ty),
            md_cell(&default),
            md_cell(desc)
        );

        if depth < 2 {
            if let Some(sub_props) = prop.get("properties").and_then(|v| v.as_object()) {
                nested.push((format!("{heading_prefix}.{key}"), sub_props));
            } else if let Some(item_props) = prop
                .get("items")
                .and_then(|v| v.get("properties"))
                .and_then(|v| v.as_object())
            {
                nested.push((format!("{heading_prefix}.{key}[]"), item_props));
            }
        }
    }
    out.push('\n');

    for (sub_title, sub_props) in nested {
        let _ = writeln!(out, "#### `{sub_title}`\n");
        render_object_tables(&sub_title, sub_props, None, depth + 1, out);
    }

    keys.len()
}

pub fn render_llms_txt() -> String {
    maps::init_builtin_maps();
    let version = charts_rs::version();
    let themes = sorted_themes();
    let fonts = loaded_fonts();
    let registered_maps = maps::list_maps();
    let limits = must_new_render_limits();
    let caps = charts_rs::mermaid_capabilities();
    let diagram_langs = charts_rs::list_diagram_languages();
    let source_formats = charts_rs::list_source_formats();
    let catalog = charts_rs::chart_catalog();
    let total_examples = examples::all_examples().count();
    let core_chart_count = catalog.len().saturating_sub(1 + diagram_langs.len());

    let mut out = String::with_capacity(20 * 1024);

    let _ = writeln!(
        out,
        "# charts-rs-web\n\n\
        > Pure-Rust HTTP and stateless MCP server powered by `charts-rs` v{version}: \
        render {} chart types ({core_chart_count} core charts + `multi` composition + {} pure-Rust diagram DSLs: {}), \
        {} Mermaid diagram types, and transpile {} structured engineering source formats (`sources`) \
        to SVG, PDF, PNG, JPEG, WebP, or AVIF with zero headless browser or Node.js dependencies.\n",
        catalog.len(),
        diagram_langs.len(),
        diagram_langs
            .iter()
            .map(|l| format!("`{}`", l.slug))
            .collect::<Vec<_>>()
            .join(", "),
        caps.supported_diagrams.len(),
        source_formats.len(),
    );

    out.push_str(
        "## HTTP API\n\n\
        - `POST /api/charts/svg`: Render chart JSON options to SVG (`image/svg+xml`).\n\
        - `POST /api/charts/pdf`: Render chart JSON options to vector PDF (`application/pdf`) with embedded subsetted fonts. Accepts optional `?scale=<1..4>` (or JSON `\"scale\"`, query takes precedence; HTTP default `1`).\n\
        - `POST /api/charts/png`: Render chart JSON options to PNG (`image/png`). Accepts optional `"
    );
    let _ = write!(
        out,
        "`quality` (`0`–`100`, default `0`; `0` keeps lossless 32-bit RGBA PNG or defaults JPEG=`92` / AVIF=`90`, `1`–`100` encodes 8-bit palette-quantized PNG (`16`–`256` colors with exact-palette fast path and alpha preservation) or sets JPEG/AVIF encoder quality; WebP is lossless) and `?scale=<1..4>` (or JSON `\"scale\"`, query takes precedence; HTTP default `1`, ignored for SVG).\n\
        - `POST /api/charts/jpeg`, `POST /api/charts/webp`, `POST /api/charts/avif`: Render chart JSON options to raster images (accepts `?scale=<1..4>` or JSON `\"scale\"`, HTTP default `1`; `quality` applies to JPEG/AVIF). All HTTP chart render routes and `GET /api/charts` apply deterministic ingress normalization (`CHARTS_DEFAULTREPAIR=true`, `?repair=true|false`) and CJK default font fallback (`CHARTS_DEFAULTCJKFONT`, else `Noto Sans SC` or first non-`Roboto` loaded font), attaching `X-Charts-Applied-Fixes` and `X-Charts-Auto-Font` headers when applied.\n\
        - `POST /api/charts/validate`: Strictly validate chart/diagram JSON without auto-repair; returns `{{\"valid\", \"issues\", \"warnings\"}}`.\n\
        - `GET /api/charts?format=<svg|pdf|png|jpeg|webp|avif>&scale=<1..4>&repair=<true|false>&watermark_text=<text>&opts=<url-encoded-json>`: GET preview endpoint (default `format=svg`, `scale=1`; also supports signed URLs via `pk`, `exp`, `sig`, and optional signed `wm`).\n\
        - `POST /api/charts/signed-url?format=<...>&scale=<1..4>&ttl=<secs>&watermark_text=<text>`: Pro Key required; mints stateless HMAC-signed unwatermarked (or custom white-label `watermark_text`) `GET /api/charts` URLs (`{{\"url\", \"path\", \"format\", \"scale\", \"expires_at\", \"watermark_text\"?}}`).\n\
        - `POST /api/charts/short-links?format=<svg|pdf|png|jpeg|webp|avif>&scale=<1..4>&ttl=<secs>&signed_read=<true|false>&expose_meta=<true|false>&watermark_text=<text>&short_link_id=<id>`: Validate, normalize/repair, trial-render, and store a 10-char NanoID short link (or fixed `4..=64`-char `short_link_id` with Pro Key) across Memory, Redis, or PostgreSQL/MySQL (Free tier capped at 24h/`86400`s; Pro Key defaults to 30d/`2592000`s and caps at 90d/`7776000`s). Returns `{{\"id\", \"path\", \"url\", \"format\", \"scale\", \"ttl\", \"expires_at\", \"applied_fixes\", \"watermarked\", \"watermark_text\"?, \"expose_meta\", \"signed_read\", \"revision\", \"is_fixed\", \"updated\"?}}`.\n\
        - `PUT /api/charts/short-links/{{id}}?format=<svg|pdf|png|jpeg|webp|avif>&scale=<1..4>&ttl=<secs>&signed_read=<true|false>&expose_meta=<true|false>&watermark_text=<text>`: Pro Key required; idempotently creates `/s/{{id}}` (`4..=64` ASCII `[A-Za-z0-9_-]`) or updates an active short link owned by the same `owner_key_id` in place (`403 short_link_forbidden` if owned by another key or anonymous; recreatable once expired). Increments `revision` to bust ETag on same-second updates and serves `Cache-Control: public, max-age=60, must-revalidate`.\n\
        - `GET /s/{{id}}` / `GET /s/{{id}}.<ext>`: Render a stored short link to SVG, PDF, or raster image (`.svg`, `.pdf`, `.png`, `.jpeg`, `.jpg`, `.webp`, `.avif` override the output format; unrecognized suffixes fall back to the stored format; also accepts optional `?format=...&scale=...` overrides; requires `?exp=...&sig=...` when `signed_read=true`; returns HTTP 404 if missing or expired).\n\
        - `GET /api/charts/short-links/{{id}}`: Retrieve stored metadata and raw `options` JSON (returns HTTP 404 if missing/expired, or 403/401 when `expose_meta=false` without matching Pro Key).\n\
        - `POST /api/reports/render`: Stateless deterministic multi-chart Markdown report renderer (`application/json` or `text/markdown`) producing multi-page A4 vector PDF (`X-Charts-Page-Count`), continuous tall PNG/SVG card, JPEG, WebP, or a short link (`output: \"short_link\"`, or fixed `short_link_id` with Pro Key); supports white-label `watermark_text` and `footer_text`.\n\
        - `GET /api/presets` & `GET /api/presets/{{name}}`: List built-in (`weekly_kpi`, `daily_inspection`, `sql_insight`, `billing_statement`, `weekly_report`) and `CHARTS_PRESET_PATH` report presets with bilingual metadata and sample payloads.\n\
        - `POST /api/templates/render`: Type-safely bind `data` (`{{path}}`, `{{$json:path}}`, `{{#each}}`) into a named `preset` or inline `template` (Chart JSON or Markdown), returning binary output or a short link (`output: \"short_link\"` / `short_link_id`), with optional `watermark_text` and `footer_text` (Markdown templates).\n\
        - `GET /api/basic-info`: Returns `{{\"families\", \"themes\", \"maps\", \"chart_types\", \"version\", \"diagram_languages\", \"source_formats\"}}`.\n\
        - `GET /api/examples`: Returns the unified gallery catalog ({total_examples} verified chart & diagram DSL examples).\n\
        - `GET /api/sources/formats`: Returns all {} deterministic source-format transpilers with descriptions and minimal examples.\n\
        - `POST /api/sources/convert`: Transpile structured input (`sql_ddl`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `markdown_outline`, `json`, `cargo_metadata`, `go_mod_graph`, `package_lock`) to Mermaid/DOT. Accepts JSON `{{\"format\", \"input\", \"render\"?, ...}}` or raw input with `?format=<slug>` (useful for JSON inputs like `open_api`/`cargo_metadata`); omit `render` to receive `{{\"format\", \"language\", \"source\"}}`, or pass `render=<svg|pdf|png|jpeg|webp|avif>&scale=<1..4>` to render directly.\n\
        - `GET /openapi.json`: OpenAPI 3.1.0 workflow schema for Dify, Coze, FastGPT, and GPT Actions (`BearerAuth`, dynamically resolved `servers[0].url`).\n\
        - `GET /llms.txt`: This concise AI/LLM service guide (`text/markdown`).\n\
        - `GET /llms-full.txt`: Complete single-file reference with full JSON option tables and all {total_examples} examples.\n\
        - `POST /api/admin/pro-keys` & `POST /api/webhooks/sponsor`: Admin key lifecycle (`PROKEY_ADMINTOKEN` Bearer auth) and sponsor webhook (`X-Webhook-Signature` HMAC verification).\n\n\
        Notes:\n\
        - Optional Pro Key authentication (`Authorization: Bearer <key>`, `X-Pro-Key`, or `?key=<key>`) applies across HTTP render/short-link endpoints and `/mcp`: Free requests include a subtle corner `vicanso` `<path>` badge (`WATERMARK_ENABLED=true`) and 60 RPM / 24h short-link limits; valid Pro Keys remove the watermark and unlock 600 RPM, 4 MiB JSON, 90d short links, fixed short-link in-place updates (`PUT /api/charts/short-links/{{id}}` / `short_link_id`), stateless white-label `watermark_text` / `footer_text` branding (also unlocked without a key when `--no-watermark` / `WATERMARK_ENABLED=false`), and Signed URL minting.\n\
        - Set `\"type\"` in the JSON payload (empty/omitted defaults to `\"bar\"`; aliases `\"multi_chart\"` -> `\"multi\"`, `\"guage\"` -> `\"gauge\"`, `\"graphviz\"` -> `\"dot\"`, `\"puml\"`/`\"plant_uml\"` -> `\"plantuml\"`, `\"structurizr\"` -> `\"c4\"`, `\"bob\"` -> `\"svgbob\"`, `\"wave_drom\"` -> `\"wavedrom\"` are accepted; unknown `\"type\"` returns HTTP 400 JSON `{{\"message\", \"category\", \"code\", \"status\"}}`).\n\
        - All 10 `sources` slugs (`sql_ddl`, `markdown_outline`, `json`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `cargo_metadata`, `go_mod_graph`, `package_lock`, plus aliases like `\"gomod\"`) or `{{\"type\": \"source\", \"format\": \"<slug>\", \"source\"|\"input\": ...}}` are also accepted directly by `/api/charts/{{svg,pdf,png,jpeg,webp,avif}}`, `GET /api/charts`, and `/api/charts/short-links`.\n\
        - Raster and PDF `scale` supports `1.0`–`4.0` (e.g. `1.5`, `2`, `3`); scaled dimensions are bounded by `max_canvas_side` (and `14400` pt for PDF).\n\
        - Set `\"compact\": true` to emit 20–30% smaller SVGs, `\"sketch\": true` (or `{{\"roughness\", \"seed\", \"font_family\"}}`) for hand-drawn sketch styling, `\"text_as_paths\": true` to outline text into `<path>` glyphs, `\"animation\": true` (or `{{\"duration_ms\", \"stagger_ms\", \"easing\"}}`) for CSS entrance animations, `\"tooltip_show\": true` for interactive SVG tooltips, inline `\"theme\"` objects (`{{\"extends\", ...}}`), and `\"dark_theme\"` (theme name or color override object) for adaptive `@media (prefers-color-scheme: dark)` SVGs.\n\n\
        ```bash\n\
        curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \\\n\
          -H 'Content-Type: application/json' \\\n\
          -d '{{\"type\":\"bar\",\"theme\":\"grafana\",\"x_axis_data\":[\"Mon\",\"Tue\"],\"series_list\":[{{\"name\":\"Visits\",\"data\":[120,185]}}]}}' -o chart.png\n\n\
        curl -sX POST http://127.0.0.1:5000/api/charts/pdf \\\n\
          -H 'Content-Type: application/json' \\\n\
          -d '{{\"type\":\"bar\",\"theme\":\"grafana\",\"x_axis_data\":[\"Mon\",\"Tue\"],\"series_list\":[{{\"name\":\"Visits\",\"data\":[120,185]}}]}}' -o chart.pdf\n\n\
        curl -sX POST http://127.0.0.1:5000/api/charts/svg \\\n\
          -H 'Content-Type: application/json' \\\n\
          -d '{{\"type\":\"d2\",\"source\":\"direction: right\\nweb -> api: HTTPS\\napi -> db: SQL\"}}' -o arch.svg\n\n\
        curl -sX POST http://127.0.0.1:5000/api/charts/svg \\\n\
          -H 'Content-Type: application/json' \\\n\
          -d '{{\"type\":\"go_mod_graph\",\"source\":\"example.com/app github.com/gin-gonic/gin@v1.10.0\"}}' -o gomod.svg\n\n\
        curl -sX POST 'http://127.0.0.1:5000/api/sources/convert?format=sql_ddl&render=svg' \\\n\
          --data-binary 'CREATE TABLE users (id INT PRIMARY KEY);' -o er.svg\n\
        ```\n\n",
        source_formats.len()
    );

    let _ = write!(
        out,
        "## MCP Server (`/mcp`)\n\n\
        Stateless Streamable HTTP MCP endpoint (`/mcp`) supporting optional Pro Key auth (`Authorization: Bearer <key>`, `X-Pro-Key`, or `/mcp?key=<key>`), rate limiting, 9 tools, and 11 resources/templates:\n\n\
        ### Tools (9)\n\
        - `list_chart_types`: Returns `chart_catalog()`, `diagram_languages`, `source_formats`, `selection_principle`, {}-type `selection_and_variant_guide`, `disambiguation_rules`, `self_correction_loop`, live themes, loaded fonts (with CJK hint), registered maps, Mermaid capabilities, and `RenderLimits`.\n\
        - `get_chart_schema(chart_type, level?, diagram_type?)`: Returns Draft 2020-12 JSON Schema (`essential` default, or `full`) with live `theme`/`dark_theme`/`font_family`/`geo_json` enums, `selection_guide`, `disambiguation_rules`, `diagram_capabilities` (for diagram types), and curated examples; when `chart_type=\"mermaid\"`, includes all {} canonical diagram examples (including `journey`, `requirementDiagram`, and Mermaid C4).\n\
        - `validate_chart(chart_type, options)`: Strictly validates against schema, `RenderLimits`, and diagram syntax without auto-repairing; returns up to 50 structured `ValidationIssue` entries + font/CJK warnings.\n\
        - `render_chart(chart_type, options, format?, scale?, repair?, output?, ttl?, signed_read?, short_link_id?, watermark_text?)`: Normalizes (repair + CJK font auto-selection), validates, and renders inline (`png` default, `jpeg`, `webp`, `pdf`, `svg`) or persists a short link when `output: \"short_link\"` or `short_link_id` is set, returning JSON `{{id, url, path, format, scale, ttl, expires_at, markdown_image, applied_fixes, revision, is_fixed}}`.\n\
        - `validate_diagram(language, source, font_family?)`: Explicitly validates diagram source strictly under one of the 8 diagram languages (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`) with line numbers, `language_mismatch` suggestions, non-fatal warnings, and per-language `RenderLimits`.\n\
        - `render_diagram(language, source, theme?, dark_theme?, font_family?, width?, height?, title_text?, compact?, sketch?, text_as_paths?, animation?, allow_links?, format?, scale?, repair?, output?, ttl?, signed_read?, short_link_id?, watermark_text?)`: Normalizes and renders diagram source inline or as a short link (`theme?` and `dark_theme?` accept either a theme name or an inline theme/color-override object; `allow_links` defaults to `false`; `scale` defaults to `2` for raster and `1` for vector `pdf`).\n\
        - `render_report(markdown, title?, theme?, font_family?, format?, scale?, quality?, repair?, output?, ttl?, signed_read?, short_link_id?, watermark_text?, footer_text?)`: Deterministically renders multi-chart Markdown reports into multi-page A4 vector PDF (default), continuous tall PNG/SVG card, JPEG, WebP, or a `/s/{{id}}` short link (`output: \"short_link\"` or Pro Key `short_link_id`).\n\
        - `render_template(preset?, template?, data, format?, scale?, quality?, repair?, output?, ttl?, signed_read?, short_link_id?, watermark_text?, footer_text?)`: Type-safely binds `data` into a named preset (`weekly_kpi`, `daily_inspection`, `sql_insight`, `billing_statement`, `weekly_report`) or inline template (Chart JSON or Markdown), rendering inline or as a short link.\n\
        - `convert_source(source_format, input, render?, theme?, font_family?, title_text?, format?, scale?, compact?, sketch?, repair?)`: Deterministically transpiles 10 structured source formats (`sql_ddl`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `markdown_outline`, `json`, `cargo_metadata`, `go_mod_graph`, `package_lock`) into Mermaid or Graphviz DOT source, optionally rendering to PNG/JPEG/WebP/PDF/SVG in one step.\n\n\
        ### MCP Resources (9 static + 2 templates)\n\
        - `charts://themes`, `charts://fonts`, `charts://maps`, `charts://diagrams`, `charts://sources`, `charts://mermaid/capabilities`, `charts://selection-guide`\n\
        - `charts://llms.txt`, `charts://llms-full.txt`\n\
        - Templates: `charts://examples/{{type}}`, `charts://examples/mermaid/{{diagram}}`\n\n\
        Workflow tip: When calling MCP to render a chart, prefer `list_chart_types` (or `charts://selection-guide`) -> `get_chart_schema(essential)` -> `render_chart` (or `validate_diagram`/`render_diagram` for diagram DSLs) to keep context compact; read `charts://llms.txt` or `charts://llms-full.txt` when full HTTP/service documentation is needed.\n\n",
        catalog.len(),
        caps.supported_diagrams.len()
    );

    out.push_str("## Live Server Capabilities\n\n");
    let _ = writeln!(out, "- **Themes** (`theme`): {}", themes.join(", "));
    let _ = writeln!(
        out,
        "- **Loaded Fonts** (`font_family`): {}",
        fonts.join(", ")
    );
    let _ = writeln!(out, "- **CJK Font Note**: {}", cjk_font_hint(&fonts));
    if registered_maps.is_empty() {
        out.push_str("- **Registered Maps** (`geo_json`): none\n");
    } else {
        out.push_str("- **Registered Maps** (`geo_json` string name):\n");
        for m in &registered_maps {
            let preview: Vec<&str> = m.regions.iter().take(50).map(String::as_str).collect();
            let suffix = if m.regions.len() > 50 {
                format!(", ... ({} total)", m.regions.len())
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "  - `{}` ({} features, {} named regions): {}{}",
                m.name,
                m.feature_count,
                m.regions.len(),
                preview.join(", "),
                suffix
            );
        }
    }
    let _ = writeln!(
        out,
        "- **Active `RenderLimits`**: `max_json_bytes={}`, `max_canvas_side={}`, `max_data_points={}`, `max_diagram_source={}`, `max_mermaid_source={}`, `max_dot_source={}`, `max_nodes={}`, `max_edges={}`, `max_nesting_depth={}`, `max_layout_work={}`, `max_svg_bytes={}`\n",
        limits.max_json_bytes,
        limits.max_canvas_side,
        limits.max_data_points,
        limits.max_diagram_source,
        limits.max_mermaid_source,
        limits.max_dot_source,
        limits.max_nodes,
        limits.max_edges,
        limits.max_nesting_depth,
        limits.max_layout_work,
        limits.max_svg_bytes
    );

    out.push_str("## Chart Selection & Variant Guide\n\n");
    let _ = writeln!(out, "{CHART_SELECTION_PRINCIPLE}\n");

    let core_entries: Vec<_> = CHART_SELECTION_GUIDE
        .iter()
        .filter(|entry| entry.category == "core")
        .collect();
    let _ = writeln!(
        out,
        "### Core Data Charts & Composition ({} types)\n",
        core_entries.len()
    );
    out.push_str("| Type | Best used for (use cases) | Prefer alternatives when | Primary data key(s) |\n|---|---|---|---|\n");
    for entry in core_entries {
        let keys = entry
            .primary_data_keys
            .iter()
            .map(|k| format!("`{k}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} |",
            md_cell(entry.chart_type),
            md_cell(entry.best_used_for),
            md_cell(entry.prefer_alternatives_when),
            md_cell(&keys)
        );
    }
    out.push('\n');

    let diagram_entries: Vec<_> = CHART_SELECTION_GUIDE
        .iter()
        .filter(|entry| entry.category == "diagram")
        .collect();
    let _ = writeln!(
        out,
        "### Diagram Languages ({} DSL types)\n",
        diagram_entries.len()
    );
    out.push_str("| Type | Best used for (use cases) | Prefer alternatives when | Primary data key(s) |\n|---|---|---|---|\n");
    for entry in diagram_entries {
        let keys = entry
            .primary_data_keys
            .iter()
            .map(|k| format!("`{k}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} |",
            md_cell(entry.chart_type),
            md_cell(entry.best_used_for),
            md_cell(entry.prefer_alternatives_when),
            md_cell(&keys)
        );
    }
    out.push('\n');

    out.push_str("### Disambiguation Rules (When to Choose A vs B)\n\n");
    for rule in DISAMBIGUATION_RULES {
        let _ = writeln!(out, "- **{}**: {}", rule.topic, rule.rule);
    }
    let _ = writeln!(
        out,
        "- **Cross-Chart Options**: {COMMON_ENHANCEMENTS_NOTE}\n"
    );

    let _ = writeln!(
        out,
        "## Minimal JSON Examples (All {} Chart Types)\n",
        catalog.len()
    );
    for info in &catalog {
        if let Some(ex) = &info.example {
            let mut obj = ex.clone();
            if let Some(map) = obj.as_object_mut()
                && !map.contains_key("type")
            {
                map.insert("type".to_string(), Value::String(info.name.to_string()));
            }
            if let Ok(line) = serde_json::to_string(&obj) {
                let _ = writeln!(out, "- `{}`: `{line}`", info.name);
            }
        }
    }
    out.push('\n');

    let _ = writeln!(
        out,
        "## Diagram Languages ({} Pure-Rust Backends)\n",
        diagram_langs.len()
    );
    out.push_str("| `type` / `language` | Aliases | Supported Constructs | Unsupported |\n|---|---|---|---|\n");
    for info in &diagram_langs {
        let aliases = if info.aliases.is_empty() {
            "—".to_string()
        } else {
            info.aliases
                .iter()
                .map(|a| format!("`{a}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let supported = info
            .supported_diagrams
            .iter()
            .take(8)
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let supported = if info.supported_diagrams.len() > 8 {
            format!("{supported}, ... ({} total)", info.supported_diagrams.len())
        } else {
            supported
        };
        let unsupported = info.unsupported_diagrams.join("; ");
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} |",
            info.slug,
            md_cell(&aliases),
            md_cell(&supported),
            md_cell(&unsupported),
        );
    }
    out.push_str("\n- **`allow_links` Policy**: Defaults to `true` on HTTP API for `mermaid` and `false` for all other diagram languages (`dot`, `c4`, `d2`, `dbml`, `plantuml`); in MCP (`render_chart`, `render_diagram`), `allow_links` defaults to `false` across all 8 diagram languages.\n\n");

    let _ = writeln!(
        out,
        "## Source-Format Transpilers ({} Deterministic Formats)\n",
        source_formats.len()
    );
    out.push_str("| `source_format` | Target Language | Description |\n|---|---|---|\n");
    for fmt in &source_formats {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | {} |",
            fmt.slug,
            fmt.target_language.as_str(),
            md_cell(fmt.description)
        );
    }
    out.push('\n');
    out.push_str(
        "All 10 formats can be transpiled via `POST /api/sources/convert` / MCP `convert_source`, or rendered directly via `/api/charts/{svg,pdf,png,jpeg,webp,avif}`, `GET /api/charts`, and `/api/charts/short-links` using `\"type\": \"<source_format>\"` (or `\"type\": \"source\", \"format\": \"<source_format>\"`) with `\"source\"` (or `\"input\"`).\n\n",
    );

    out.push_str("## Mermaid Specification\n\n");
    let _ = writeln!(
        out,
        "- **{} Canonical Diagrams**: {}",
        caps.supported_diagrams.len(),
        caps.supported_diagrams
            .iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        out,
        "- **{} Aliases**: {}",
        caps.diagram_aliases.len(),
        caps.diagram_aliases
            .iter()
            .map(|(a, c)| format!("`{a}` -> `{c}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        out,
        "- **Unsupported Diagrams (do not generate)**: {}",
        caps.unsupported_diagrams
            .iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        out,
        "- **Flowchart v11 `@{{ shape, label }}` Names**: {}",
        caps.v11_shapes.join(", ")
    );
    let _ = writeln!(
        out,
        "- **Frontmatter / `%%{{init}}%%` Config Keys**: {}",
        caps.init_config_keys
            .iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        out,
        "- **Supported Features**: {}",
        caps.features.join("; ")
    );
    let _ = writeln!(
        out,
        "- **Known Limitations**: {}",
        caps.limitations.join("; ")
    );
    out.push_str("- **`allow_links` Policy**: `true` by default on HTTP API (allowing `http://`, `https://`, `mailto:`, and relative URLs only); `false` by default in MCP `render_diagram` and `render_chart(\"mermaid\")`.\n\n");

    let _ = writeln!(
        out,
        "## Graphviz DOT Specification\n\n\
        - **Directed Graphs (`digraph`)**: Rendered via the pure-Rust layered Sugiyama engine with `rankdir` (`TB`/`LR`/`BT`/`RL`), `rank=same`, nested `subgraph cluster_*` containers, `record` / `Mrecord` shapes, HTML-like `<table>` cell `:port` anchors, orthogonal/spline/polyline edge routing, and `constraint=false` cross edges.\n\
        - **Undirected & Force Graphs (`graph`, `layout=neato|fdp|circo`)**: Supported for network topologies and circular graphs.\n\
        - **`allow_links` Policy**: `false` by default on **both** HTTP API and MCP (`DotChart::allow_links` defaults to `false`; set `\"allow_links\": true` explicitly to emit safe `http://`, `https://`, `mailto:`, or relative `<a href>` wrappers).\n\
        - **Styling & Limits**: Supports `theme`, `font_family`, `title_*`/`sub_title_*`, `texts`, `compact`, `sketch` (`true` or `{{\"roughness\", \"seed\", \"font_family\"}}`), and `max_dot_source` ({} bytes).\n",
        limits.max_dot_source
    );

    out.push_str(
        "## Validation & Error Self-Correction\n\n\
        - Invalid JSON or options are rejected explicitly rather than silently ignored.\n\
        - HTTP errors return `{ \"message\": \"...\", \"category\": \"charts|mermaid|dot|c4|d2|dbml|plantuml|wavedrom|svgbob|sources|font|json|charts_encoder\", \"code\": \"...\", \"status\": 400 }`.\n\
        - MCP `validate_chart` / `render_chart` return up to 50 structured `ValidationIssue` entries (`code`: `unknown_field` | `invalid_type` | `invalid_enum` | `out_of_range` | `invalid_color` | `unknown_theme` | `unknown_map` | `missing_required` | `limit_exceeded` | `<lang>_syntax`, plus `path`, `message`, `expected`, `suggestion`, `line`) and non-blocking CJK/font `warnings`; `validate_diagram` / `render_diagram` return structured `DiagramValidation` issues (`severity`, `code`, `line`, `message`, `suggestion`).\n\
        - **Recommended LLM self-correction loop**: `validate_chart` (or `validate_diagram`) -> apply all `suggestion` / `expected` / `line` fixes -> retry `render_chart` (or `render_diagram`).\n\n"
    );

    let _ = writeln!(
        out,
        "## References\n\n\
        - Full service & schema reference: `/llms-full.txt` (or MCP resource `charts://llms-full.txt`)\n\
        - Upstream `charts-rs` JSON reference: https://github.com/vicanso/charts-rs/blob/v{version}/docs/json.md\n\
        - Upstream `charts-rs` Guide: https://github.com/vicanso/charts-rs/blob/v{version}/docs/guide.md"
    );

    out
}

pub fn render_llms_full_txt() -> String {
    let mut out = render_llms_txt();
    out.push_str("\n\n---\n\n");

    out.push_str(
        "## Value Types\n\n\
        | Type | Written as |\n|---|---|\n\
        | number | Any JSON number |\n\
        | integer | Non-negative whole number (ticks/splits 0–1000, indexes 0–1,000,000) |\n\
        | color | `\"#rgb\"`, `\"#rgba\"`, `\"#rrggbb\"`, `\"#rrggbbaa\"`, `\"rgb(...)\"`, `\"rgba(...)\"`, or `\"transparent\"` |\n\
        | margin | Single number for all 4 sides, or `{\"left\", \"top\", \"right\", \"bottom\"}` |\n\
        | scale | `\"linear\"`, `\"log\"`, `\"log2\"`, `\"log10\"`, or `{\"type\": \"log\", \"base\": 5}` |\n\
        | x value | Number or date string (`\"2024-03-01\"`, `\"2024-03-01 08:30\"`, RFC3339); numbers on a time axis are unix seconds |\n\
        | number[] | Array of numbers (`null` represents a missing data point) |\n\
        | color[] | Array of colors (`null` keeps the default at that index) |\n\n"
    );

    out.push_str("## Complete JSON Options Reference\n\n");

    let mut common_keys = HashSet::new();
    if let Ok(line_schema) = charts_rs::chart_json_schema("line")
        && let Some(props) = line_schema.get("properties").and_then(|v| v.as_object())
    {
        for k in props.keys() {
            common_keys.insert(k.clone());
        }
        out.push_str("### Common Options\n\n");
        out.push_str(
            "Accepted by all chart types except `table`, `multi`, and diagram DSLs (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`) (charts ignore keys inapplicable to them).\n\n",
        );
        render_object_tables("common", props, None, 0, &mut out);
    }

    for info in charts_rs::chart_catalog() {
        let _ = writeln!(out, "### `{}`\n", info.name);
        if !info.description.is_empty() {
            let _ = writeln!(out, "{}\n", info.description);
        }
        if let Ok(schema) = charts_rs::chart_json_schema(info.name)
            && let Some(props) = schema.get("properties").and_then(|v| v.as_object())
        {
            let skip = if matches!(info.name, "table" | "multi")
                || crate::mcp::is_diagram_chart_type(info.name)
            {
                None
            } else {
                Some(&common_keys)
            };
            let rendered = render_object_tables(info.name, props, skip, 0, &mut out);
            if rendered == 0 {
                out.push_str("_Uses Common Options only._\n\n");
            }
        }
    }

    let catalog = examples::catalog();
    let total_examples: usize = catalog.categories.iter().map(|c| c.items.len()).sum();
    let _ = writeln!(
        out,
        "## Curated Chart & Diagram DSL Examples ({total_examples} Verified Examples)\n"
    );
    for cat in &catalog.categories {
        let _ = writeln!(out, "### {} ({})\n", cat.title_en, cat.title_zh);
        for item in &cat.items {
            if let Some(diag) = &item.diagram_type {
                let _ = writeln!(
                    out,
                    "#### `{}` — {} / {} (`type: \"{}\"`, diagram: `{}`)\n",
                    item.id, item.label_en, item.label_zh, item.chart_type, diag
                );
            } else {
                let _ = writeln!(
                    out,
                    "#### `{}` — {} / {} (`type: \"{}\"`)\n",
                    item.id, item.label_en, item.label_zh, item.chart_type
                );
            }
            if !item.hint_en.is_empty() {
                let _ = writeln!(out, "{}\n", item.hint_en);
            }
            if let Ok(pretty) = serde_json::to_string_pretty(&item.options) {
                let _ = writeln!(out, "```json\n{pretty}\n```\n");
            }
        }
    }

    out.push_str(
        "## Keys for Tools\n\n\
        Additional top-level keys accepted by `charts-rs-web` endpoints and tools alongside `charts-rs` options:\n\n\
        | Key | Type | Default | Description |\n|---|---|---|---|\n\
        | `type` | string | `\"bar\"` | Chart or diagram language type (`bar`, `line`, `mermaid`, `d2`, etc.). Ignored by typed `from_json` constructors. |\n\
        | `quality` | number | `0` | Raster encoding quality `0`–`100` (`0` uses lossless 32-bit RGBA PNG or JPEG=`92` / AVIF=`90`; `1`–`100` encodes 8-bit palette-quantized PNG (`16`–`256` colors, preserving alpha) or sets JPEG/AVIF quality; WebP is lossless). |\n\
        | `scale` | number | `1` (HTTP & MCP PDF) / `2` (MCP raster) | HiDPI raster pixel or PDF page scale factor in `1.0`–`4.0` (ignored for SVG). |\n"
    );

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llms_txt_includes_runtime_catalog_and_mermaid_spec() {
        let txt = render_llms_txt();
        assert!(txt.contains("# charts-rs-web"));
        assert!(txt.contains(charts_rs::version()));
        assert!(txt.contains("/api/charts/png"));
        assert!(txt.contains("/mcp"));
        assert!(txt.contains("charts://llms.txt"));
        assert!(txt.contains("demo"));
        assert!(txt.contains("Alder"));

        for chart_type in charts_rs::list_chart_types() {
            assert!(
                txt.contains(&format!("`{chart_type}`")),
                "llms.txt missing chart type {chart_type}"
            );
        }
        let caps = charts_rs::mermaid_capabilities();
        for diag in caps.supported_diagrams {
            assert!(
                txt.contains(diag),
                "llms.txt missing mermaid diagram {diag}"
            );
        }
        assert!(txt.contains("max_dot_source"));
        assert!(txt.contains("max_diagram_source"));
        assert!(txt.contains("max_nodes"));
        assert!(txt.contains("max_svg_bytes"));
        assert!(txt.contains("charts://diagrams"));
        assert!(txt.contains("charts://sources"));
        assert!(txt.contains("charts://selection-guide"));
        assert!(txt.contains("/api/sources/convert"));
        assert!(txt.contains(r#""type": "source""#));
        assert!(txt.contains("### Core Data Charts & Composition"));
        assert!(txt.contains("### Diagram Languages"));
        assert!(txt.contains("### Disambiguation Rules"));
        assert!(txt.contains("## Diagram Languages"));
        assert!(txt.contains("## Source-Format Transpilers"));
        assert!(txt.contains("## Graphviz DOT Specification"));
        assert!(txt.contains("journey"));
        assert!(txt.contains("requirementDiagram"));
        assert!(txt.contains("zenuml"));
        assert!(txt.contains("gitGraph"));
        assert!(txt.contains("C4Container"));
        assert!(txt.contains("dark_theme"));
        assert!(txt.contains("text_as_paths"));
        assert!(txt.contains("/api/charts/pdf"));
        assert!(txt.contains("application/pdf"));
        assert!(txt.contains("/openapi.json"));
        assert!(txt.contains("/api/charts/validate"));
        assert!(txt.contains("/api/charts/signed-url"));
        assert!(txt.contains("PUT /api/charts/short-links/"));
        assert!(txt.contains("watermark_text"));
        assert!(txt.contains("/api/reports/render"));
        assert!(txt.contains("/api/templates/render"));
        assert!(txt.contains("/api/presets"));
        assert!(txt.contains("render_report"));
        assert!(txt.contains("render_template"));
        assert!(txt.contains("X-Charts-Applied-Fixes"));
        assert!(txt.contains("Authorization: Bearer"));
    }

    #[test]
    fn llms_full_txt_includes_schemas_and_all_examples() {
        let short = render_llms_txt();
        let full = render_llms_full_txt();
        assert!(full.starts_with(&short));
        assert!(full.contains("## Complete JSON Options Reference"));
        assert!(full.contains("### Common Options"));
        assert!(full.contains("### `mermaid`"));
        assert!(full.contains("### `dot`"));
        assert!(full.contains("### `c4`"));
        assert!(full.contains("### `d2`"));
        assert!(full.contains("### `dbml`"));
        assert!(full.contains("### `plantuml`"));
        assert!(full.contains("### `wavedrom`"));
        assert!(full.contains("### `svgbob`"));
        assert!(full.contains("### `stat`"));
        assert!(full.contains("### `timeline`"));
        assert!(full.contains("### `venn`"));
        assert!(full.contains("### `word_cloud`"));
        assert!(full.contains("### `table`"));
        assert!(full.contains("### `multi`"));
        assert!(full.contains("## Keys for Tools"));
        assert!(full.contains("value_precision"));

        for item in examples::all_examples() {
            assert!(
                full.contains(&format!("#### `{}`", item.id)),
                "llms-full.txt missing curated example {}",
                item.id
            );
        }
    }
}
