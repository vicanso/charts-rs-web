use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::Request;
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use charts_rs::{RenderLimits, SchemaLevel, ValidationIssue};
use parking_lot::RwLock;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ListResourceTemplatesResult, ListResourcesResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    Resource, ResourceContents, ResourceTemplate, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::cache;
use crate::config::{
    ShortLinkConfig, WatermarkConfig, must_new_mcp_config, must_new_pro_key_config,
    must_new_render_limits, must_new_watermark_config,
};
use crate::controller::{
    CreateShortLinkResponse, DEFAULT_MCP_SCALE, FormatType, PersistShortLinkCoreParams,
    encode_svg_owned, extract_and_strip_scale, extract_and_strip_watermark_text, extract_client_ip,
    extract_pro_key_from_request, normalize_chart_type, persist_short_link_core,
    rate_limited_response, render_limits_for_tier, resolve_request_origin,
    validate_custom_brand_text, validate_fixed_short_link_id, validate_render_input_with_limits,
    validate_scale,
};
use crate::error::HttpError;
use crate::examples::{self, ExampleItem};
use crate::llms;
use crate::maps;
#[cfg(test)]
use crate::normalize::collect_font_warnings;
use crate::normalize::{
    NormalizationReport, NormalizeEnv, collect_font_warnings_with_fonts, loaded_fonts_ordered,
    normalize_chart_value_env, normalize_diagram_input_env,
};
use crate::pro_key::{AuthTier, ProKeyService, RateLimitDecision, RateLimiter};
use crate::report::{self, ReportRenderRequest};
use crate::short_link::{MemoryStore, ShortLinkService, ShortLinkStore};
use crate::template::{self, TemplateSpec};

fn server_instructions() -> String {
    format!(
        "Pure-Rust charting & diagram SVG/PDF/raster renderer (`charts-rs` {}). \
{CHART_SELECTION_PRINCIPLE} Prefer dedicated core JSON charts over Mermaid chart adapters whenever structured validation, dual axes, formatters, themes, or `MultiChart` alignment are needed. \
Workflow: (1) Call `list_chart_types` (or read `charts://selection-guide` and other `charts://` resources) to inspect all {} supported chart types (including `multi` and 8 diagram DSLs: `mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`), 10 deterministic source-format transpilers (`sources`), disambiguation rules, live themes, loaded fonts, registered GeoJSON maps, and limits. \
(2) Call `get_chart_schema` (default `essential`) for the chosen `chart_type` to get its JSON Schema with live `theme`/`font_family`/`geo_json` enums, `selection_guide`, `disambiguation_rules`, `diagram_capabilities`, and curated examples; pass `diagram_type` with `chart_type: \"mermaid\"` to filter the {} canonical Mermaid examples (including Mermaid C4). \
(3) Call `render_chart` for JSON charts, `validate_diagram` / `render_diagram` for diagram source text, `render_report` for multi-chart Markdown reports (multi-page A4 vector PDF or tall PNG/SVG card), `render_template` for named presets (`weekly_kpi`, `daily_inspection`, `sql_insight`, `billing_statement`, `weekly_report`) or inline templates, or `convert_source` to transpile SQL DDL / OpenAPI / JSON Schema / GraphQL / Protobuf / Markdown / Cargo / Go / npm lockfiles into Mermaid or DOT. Pass `output: \"short_link\"` on `render_chart`, `render_diagram`, `render_report`, or `render_template` to persist a reachable `/s/{{id}}` URL + `markdown_image` instead of inline blobs (`ttl` capped at 24h for Free tier; 30d default / 90d cap and unwatermarked rendering with Pro Key via `Authorization: Bearer`, `X-Pro-Key`, or `/mcp?key=`), or pass `short_link_id` (`4..=64` chars `[A-Za-z0-9_-]`) with a Pro Key to idempotently create or update a fixed `/s/{{id}}` link in place (`revision` increments and busts ETag). Pro Keys (and self-hosted `--no-watermark` instances) can also pass `watermark_text` (or `footer_text` on reports/Markdown templates) for stateless white-label attribution. Self-correction loop: run `validate_chart` / `validate_diagram` -> apply returned `suggestion` / `expected` / `line` fixes -> retry `render_chart` / `render_diagram`. Raster formats (`png` default, `jpeg`, `webp`) default to `scale: 2` (range `1`–`4`) and lossless RGBA PNG (`quality: 0`); vector `pdf` returns an embedded `application/pdf` blob resource (default `scale: 1`); `allow_links` defaults to `false` across all diagram languages. \
Important: If the chart contains Chinese/Japanese/Korean (CJK) text, omit `font_family` for automatic CJK fallback (`Noto Sans SC` / `CHARTS_DEFAULTCJKFONT`) or explicitly specify a loaded CJK font. \
For whole-service/HTTP API documentation rather than single-chart rendering, read MCP resources `charts://llms.txt` (concise guide) or `charts://llms-full.txt` (complete reference); prefer `list_chart_types`, `charts://selection-guide`, and `get_chart_schema` for normal rendering to keep context compact.",
        charts_rs::version(),
        charts_rs::list_chart_types().len(),
        charts_rs::mermaid_capabilities().supported_diagrams.len(),
    )
}

pub(crate) fn is_diagram_chart_type(chart_type: &str) -> bool {
    matches!(
        chart_type,
        "mermaid" | "dot" | "dbml" | "wavedrom" | "svgbob" | "plantuml" | "c4" | "d2"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum ChartType {
    Bar,
    BoxPlot,
    Bullet,
    #[serde(alias = "structurizr")]
    C4,
    Calendar,
    Candlestick,
    Chord,
    D2,
    Dbml,
    #[serde(alias = "graphviz")]
    Dot,
    Funnel,
    Gantt,
    #[serde(alias = "guage")]
    Gauge,
    Graph,
    Heatmap,
    Histogram,
    HorizontalBar,
    Line,
    Lines,
    Map,
    Mermaid,
    #[serde(alias = "multi_chart")]
    Multi,
    Parallel,
    Pie,
    #[serde(alias = "puml", alias = "plant_uml")]
    Plantuml,
    PolarBar,
    Radar,
    Sankey,
    Scatter,
    Stat,
    Sunburst,
    #[serde(alias = "bob")]
    Svgbob,
    Table,
    ThemeRiver,
    Timeline,
    Tree,
    Treemap,
    Venn,
    Waterfall,
    #[serde(alias = "wave_drom")]
    Wavedrom,
    WordCloud,
}

impl ChartType {
    fn as_str(self) -> &'static str {
        match self {
            ChartType::Bar => "bar",
            ChartType::BoxPlot => "box_plot",
            ChartType::Bullet => "bullet",
            ChartType::C4 => "c4",
            ChartType::Calendar => "calendar",
            ChartType::Candlestick => "candlestick",
            ChartType::Chord => "chord",
            ChartType::D2 => "d2",
            ChartType::Dbml => "dbml",
            ChartType::Dot => "dot",
            ChartType::Funnel => "funnel",
            ChartType::Gantt => "gantt",
            ChartType::Gauge => "gauge",
            ChartType::Graph => "graph",
            ChartType::Heatmap => "heatmap",
            ChartType::Histogram => "histogram",
            ChartType::HorizontalBar => "horizontal_bar",
            ChartType::Line => "line",
            ChartType::Lines => "lines",
            ChartType::Map => "map",
            ChartType::Mermaid => "mermaid",
            ChartType::Multi => "multi",
            ChartType::Parallel => "parallel",
            ChartType::Pie => "pie",
            ChartType::Plantuml => "plantuml",
            ChartType::PolarBar => "polar_bar",
            ChartType::Radar => "radar",
            ChartType::Sankey => "sankey",
            ChartType::Scatter => "scatter",
            ChartType::Stat => "stat",
            ChartType::Sunburst => "sunburst",
            ChartType::Svgbob => "svgbob",
            ChartType::Table => "table",
            ChartType::ThemeRiver => "theme_river",
            ChartType::Timeline => "timeline",
            ChartType::Tree => "tree",
            ChartType::Treemap => "treemap",
            ChartType::Venn => "venn",
            ChartType::Waterfall => "waterfall",
            ChartType::Wavedrom => "wavedrom",
            ChartType::WordCloud => "word_cloud",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum SchemaLevelParam {
    #[default]
    Essential,
    Full,
}

impl From<SchemaLevelParam> for SchemaLevel {
    fn from(value: SchemaLevelParam) -> Self {
        match value {
            SchemaLevelParam::Essential => SchemaLevel::Essential,
            SchemaLevelParam::Full => SchemaLevel::Full,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum ImageFormat {
    Svg,
    Pdf,
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl From<ImageFormat> for FormatType {
    fn from(value: ImageFormat) -> Self {
        match value {
            ImageFormat::Svg => FormatType::Svg,
            ImageFormat::Pdf => FormatType::Pdf,
            ImageFormat::Png => FormatType::Png,
            ImageFormat::Jpeg => FormatType::Jpeg,
            ImageFormat::Webp => FormatType::Webp,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum DiagramLanguageParam {
    Mermaid,
    #[serde(alias = "graphviz")]
    Dot,
    Dbml,
    #[serde(alias = "wave_drom")]
    Wavedrom,
    #[serde(alias = "puml", alias = "plant_uml")]
    Plantuml,
    #[serde(alias = "structurizr")]
    C4,
    #[serde(alias = "bob")]
    Svgbob,
    D2,
}

impl From<DiagramLanguageParam> for charts_rs::DiagramLanguage {
    fn from(value: DiagramLanguageParam) -> Self {
        match value {
            DiagramLanguageParam::Mermaid => charts_rs::DiagramLanguage::Mermaid,
            DiagramLanguageParam::Dot => charts_rs::DiagramLanguage::Dot,
            DiagramLanguageParam::Dbml => charts_rs::DiagramLanguage::Dbml,
            DiagramLanguageParam::Wavedrom => charts_rs::DiagramLanguage::WaveDrom,
            DiagramLanguageParam::Plantuml => charts_rs::DiagramLanguage::PlantUml,
            DiagramLanguageParam::C4 => charts_rs::DiagramLanguage::C4,
            DiagramLanguageParam::Svgbob => charts_rs::DiagramLanguage::Svgbob,
            DiagramLanguageParam::D2 => charts_rs::DiagramLanguage::D2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum SourceFormatParam {
    #[serde(alias = "sql", alias = "ddl", alias = "sql-ddl")]
    SqlDdl,
    #[serde(alias = "markdown", alias = "md", alias = "markdown-outline")]
    MarkdownOutline,
    Json,
    #[serde(alias = "openapi", alias = "swagger", alias = "open-api")]
    OpenApi,
    #[serde(alias = "jsonschema", alias = "json-schema")]
    JsonSchema,
    #[serde(alias = "graphql", alias = "gql", alias = "graphql-sdl")]
    GraphqlSdl,
    #[serde(alias = "proto", alias = "proto3", alias = "proto2")]
    Protobuf,
    #[serde(alias = "cargo", alias = "cargo-metadata")]
    CargoMetadata,
    #[serde(alias = "gomod", alias = "go_mod", alias = "go-mod-graph")]
    GoModGraph,
    #[serde(
        alias = "npm_lock",
        alias = "package-lock",
        alias = "package_lock_json"
    )]
    PackageLock,
}

impl From<SourceFormatParam> for charts_rs::SourceFormat {
    fn from(value: SourceFormatParam) -> Self {
        match value {
            SourceFormatParam::SqlDdl => charts_rs::SourceFormat::SqlDdl,
            SourceFormatParam::MarkdownOutline => charts_rs::SourceFormat::MarkdownOutline,
            SourceFormatParam::Json => charts_rs::SourceFormat::Json,
            SourceFormatParam::OpenApi => charts_rs::SourceFormat::OpenApi,
            SourceFormatParam::JsonSchema => charts_rs::SourceFormat::JsonSchema,
            SourceFormatParam::GraphqlSdl => charts_rs::SourceFormat::GraphqlSdl,
            SourceFormatParam::Protobuf => charts_rs::SourceFormat::Protobuf,
            SourceFormatParam::CargoMetadata => charts_rs::SourceFormat::CargoMetadata,
            SourceFormatParam::GoModGraph => charts_rs::SourceFormat::GoModGraph,
            SourceFormatParam::PackageLock => charts_rs::SourceFormat::PackageLock,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct GetChartSchemaParams {
    /// Chart type name (e.g. "bar", "line", "pie", "stat", "timeline", "venn", "word_cloud", "map", "multi", "mermaid", "dot", "c4", "d2", "dbml", "plantuml", "wavedrom", "svgbob").
    chart_type: ChartType,
    /// Schema detail level: "essential" (compact, default) or "full" (all styling keys).
    #[serde(default)]
    level: SchemaLevelParam,
    /// Optional Mermaid diagram keyword (e.g. "sequenceDiagram", "erDiagram", "gitGraph", "journey", "requirementDiagram", "C4Container") to filter returned Mermaid examples when chart_type is "mermaid".
    #[serde(default)]
    diagram_type: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ValidateChartParams {
    /// Chart type to validate against.
    chart_type: ChartType,
    /// Chart JSON options object to validate.
    options: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum McpOutputMode {
    #[default]
    Inline,
    ShortLink,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderChartParams {
    /// Chart type to render.
    chart_type: ChartType,
    /// Chart JSON options object. Call `get_chart_schema` first to see accepted keys and examples.
    options: Map<String, Value>,
    /// Output format: "png" (default), "jpeg", "webp", "pdf" (vector PDF embedded resource), or "svg" (returned as text).
    #[serde(default)]
    format: ImageFormat,
    /// Optional scale factor in 1.0..=4.0 (default 2.0 for raster PNG/JPEG/WebP, 1.0 for vector PDF; ignored for SVG).
    #[serde(default)]
    scale: Option<f32>,
    /// Whether to apply deterministic ingress repairs (strip Markdown fences, normalize theme/enum casing, numeric/boolean strings). Defaults to server config `defaultRepair` (true).
    #[serde(default)]
    repair: Option<bool>,
    /// Delivery mode: "inline" (default, returns embedded image/PDF/SVG) or "short_link" (persists a `/s/{id}` URL + `markdown_image`).
    #[serde(default)]
    output: Option<McpOutputMode>,
    /// Optional short-link TTL in seconds when `output: "short_link"` (Free max 86400; Pro default 30d, max 90d).
    #[serde(default)]
    ttl: Option<u64>,
    /// Whether `/s/{id}` short links require an HMAC `?exp=...&sig=...` read token when `output: "short_link"`.
    #[serde(default)]
    signed_read: Option<bool>,
    /// Optional fixed short-link ID (`4..=64` ASCII `[A-Za-z0-9_-]`, Pro Key required) to idempotently create or update `/s/{id}` in place.
    #[serde(default)]
    short_link_id: Option<String>,
    /// Optional custom white-label corner badge text (max 64 single-line chars; requires Pro Key when server watermark is enabled).
    #[serde(default)]
    watermark_text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ValidateDiagramParams {
    /// Explicit diagram language slug or alias (e.g. "mermaid", "dot", "dbml", "wavedrom", "svgbob", "plantuml", "c4", "d2").
    language: DiagramLanguageParam,
    /// Diagram source text to validate.
    source: String,
    /// Optional font family intended for rendering; checked against loaded server fonts.
    #[serde(default)]
    font_family: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
#[schemars(inline)]
enum ThemeParam {
    Name(String),
    Inline(Map<String, Value>),
}

impl From<&str> for ThemeParam {
    fn from(value: &str) -> Self {
        Self::Name(value.to_string())
    }
}

impl From<String> for ThemeParam {
    fn from(value: String) -> Self {
        Self::Name(value)
    }
}

impl ThemeParam {
    fn into_non_empty_value(self) -> Option<Value> {
        match self {
            Self::Name(s) => (!s.trim().is_empty()).then_some(Value::String(s)),
            Self::Inline(map) => Some(Value::Object(map)),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderDiagramParams {
    /// Explicit diagram language slug or alias ("mermaid", "dot", "dbml", "wavedrom", "svgbob", "plantuml", "c4", "d2").
    language: DiagramLanguageParam,
    /// Diagram source text.
    source: String,
    /// Optional theme name (e.g. "light", "dark", "grafana", "shadcn") or inline theme override object (`{"extends"?: "dark", ...}`).
    #[serde(default)]
    theme: Option<ThemeParam>,
    /// Optional dark-mode theme name or inline color override object (`{"extends"?: "dark", ...}`) for adaptive `@media (prefers-color-scheme: dark)` SVGs.
    #[serde(default)]
    dark_theme: Option<ThemeParam>,
    /// Optional font family from loaded server fonts (set a CJK font like "Noto Sans SC" when text contains CJK characters).
    #[serde(default)]
    font_family: Option<String>,
    /// Optional target width in pixels (omit for auto-sizing on graph/diagram engines).
    #[serde(default)]
    width: Option<f32>,
    /// Optional target height in pixels (omit for auto-sizing on graph/diagram engines).
    #[serde(default)]
    height: Option<f32>,
    /// Optional title text displayed above the diagram.
    #[serde(default)]
    title_text: Option<String>,
    /// Whether SVG output compacts paths and strips insignificant whitespace.
    #[serde(default)]
    compact: Option<bool>,
    /// Whether to apply hand-drawn sketch styling.
    #[serde(default)]
    sketch: Option<bool>,
    /// Whether to outline SVG `<text>` elements into vector `<path>` glyphs for font-independent rendering.
    #[serde(default)]
    text_as_paths: Option<bool>,
    /// Whether to enable CSS entrance animations in SVG output.
    #[serde(default)]
    animation: Option<bool>,
    /// Whether click/URL directives emit SVG `<a href>` links. Defaults to `false` for untrusted input safety.
    #[serde(default)]
    allow_links: Option<bool>,
    /// Output format: "png" (default), "jpeg", "webp", "pdf" (vector PDF embedded resource), or "svg".
    #[serde(default)]
    format: ImageFormat,
    /// Optional scale factor in 1.0..=4.0 (default 2.0 for raster PNG/JPEG/WebP, 1.0 for vector PDF; ignored for SVG).
    #[serde(default)]
    scale: Option<f32>,
    /// Whether to apply deterministic ingress repairs (strip BOM, normalize CRLF, strip enclosing Markdown fences). Defaults to server config `defaultRepair` (true).
    #[serde(default)]
    repair: Option<bool>,
    /// Delivery mode: "inline" (default, returns embedded image/PDF/SVG) or "short_link" (persists a `/s/{id}` URL + `markdown_image`).
    #[serde(default)]
    output: Option<McpOutputMode>,
    /// Optional short-link TTL in seconds when `output: "short_link"`.
    #[serde(default)]
    ttl: Option<u64>,
    /// Whether `/s/{id}` short links require an HMAC `?exp=...&sig=...` read token when `output: "short_link"`.
    #[serde(default)]
    signed_read: Option<bool>,
    /// Optional fixed short-link ID (`4..=64` ASCII `[A-Za-z0-9_-]`, Pro Key required) to idempotently create or update `/s/{id}` in place.
    #[serde(default)]
    short_link_id: Option<String>,
    /// Optional custom white-label corner badge text (max 64 single-line chars; requires Pro Key when server watermark is enabled).
    #[serde(default)]
    watermark_text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderReportParams {
    /// Markdown report text supporting `#`..`###` headings, lists, GFM tables, `---` page breaks, and fenced chart/diagram blocks.
    markdown: String,
    /// Optional override title printed in running header / first page header.
    #[serde(default)]
    title: Option<String>,
    /// Optional theme name propagated to embedded charts that omit `theme`.
    #[serde(default)]
    theme: Option<String>,
    /// Optional font family override for prose and embedded charts.
    #[serde(default)]
    font_family: Option<String>,
    /// Output format: "pdf" (default, multi-page A4 vector PDF), "png", "svg", "webp", or "jpeg".
    #[serde(default)]
    format: Option<ImageFormat>,
    /// Optional raster scale factor in 1.0..=4.0 (default 2.0 for raster, 1.0 for PDF/SVG).
    #[serde(default)]
    scale: Option<f32>,
    /// PNG/JPEG quality (1..=100; 0 keeps lossless RGBA PNG or JPEG=92; WebP is lossless).
    #[serde(default)]
    quality: Option<u8>,
    /// Whether to normalize & repair embedded charts/diagrams (defaults to server `defaultRepair`).
    #[serde(default)]
    repair: Option<bool>,
    /// Delivery mode: "inline" (default) or "short_link".
    #[serde(default)]
    output: Option<McpOutputMode>,
    /// Optional short-link TTL in seconds when `output: "short_link"`.
    #[serde(default)]
    ttl: Option<u64>,
    /// Whether `/s/{id}` short links require an HMAC read token when `output: "short_link"`.
    #[serde(default)]
    signed_read: Option<bool>,
    /// Optional fixed short-link ID (`4..=64` ASCII `[A-Za-z0-9_-]`, Pro Key required) to idempotently create or update `/s/{id}` in place.
    #[serde(default)]
    short_link_id: Option<String>,
    /// Optional custom white-label corner badge text (max 64 single-line chars; requires Pro Key when server watermark is enabled).
    #[serde(default)]
    watermark_text: Option<String>,
    /// Optional custom white-label report footer text (max 64 single-line chars; requires Pro Key when server watermark is enabled).
    #[serde(default)]
    footer_text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderTemplateParams {
    /// Named built-in or custom preset (e.g. "weekly_kpi", "daily_inspection", "sql_insight", "billing_statement", "weekly_report"). Exactly one of `preset` or `template` is required.
    #[serde(default)]
    preset: Option<String>,
    /// Inline Chart JSON object or Markdown template string with `{{path}}` / `{{$json:path}}` / `{{#each}}` placeholders.
    #[serde(default)]
    template: Option<Value>,
    /// JSON object binding variables referenced by `preset` or `template`.
    data: Value,
    /// Output format ("pdf" default for Markdown templates, "png" default for Chart JSON templates).
    #[serde(default)]
    format: Option<ImageFormat>,
    /// Optional raster scale factor in 1.0..=4.0 (default 2.0 for raster, 1.0 for PDF/SVG).
    #[serde(default)]
    scale: Option<f32>,
    /// PNG/JPEG quality (1..=100; 0 keeps lossless RGBA PNG or JPEG=92; WebP is lossless).
    #[serde(default)]
    quality: Option<u8>,
    /// Whether to normalize & repair rendered output (defaults to server `defaultRepair`).
    #[serde(default)]
    repair: Option<bool>,
    /// Delivery mode: "inline" (default) or "short_link".
    #[serde(default)]
    output: Option<McpOutputMode>,
    /// Optional short-link TTL in seconds when `output: "short_link"`.
    #[serde(default)]
    ttl: Option<u64>,
    /// Whether `/s/{id}` short links require an HMAC read token when `output: "short_link"`.
    #[serde(default)]
    signed_read: Option<bool>,
    /// Optional fixed short-link ID (`4..=64` ASCII `[A-Za-z0-9_-]`, Pro Key required) to idempotently create or update `/s/{id}` in place.
    #[serde(default)]
    short_link_id: Option<String>,
    /// Optional custom white-label corner badge text (max 64 single-line chars; requires Pro Key when server watermark is enabled).
    #[serde(default)]
    watermark_text: Option<String>,
    /// Optional custom white-label report footer text for Markdown templates (max 64 single-line chars; requires Pro Key when server watermark is enabled).
    #[serde(default)]
    footer_text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ConvertSourceParams {
    /// Deterministic source format slug ("sql_ddl", "markdown_outline", "json", "open_api", "json_schema", "graphql_sdl", "protobuf", "cargo_metadata", "go_mod_graph", "package_lock").
    source_format: SourceFormatParam,
    /// Raw structured input text or JSON document to transpile into Mermaid or Graphviz DOT source.
    input: String,
    /// Set true to also render the transpiled diagram to an image/PDF/SVG (default: false, returns converted source only).
    #[serde(default)]
    render: Option<bool>,
    /// Optional theme name or inline theme override object (`{"extends"?: "dark", ...}`) when `render` is true.
    #[serde(default)]
    theme: Option<ThemeParam>,
    /// Optional font family when `render` is true.
    #[serde(default)]
    font_family: Option<String>,
    /// Optional title text when `render` is true.
    #[serde(default)]
    title_text: Option<String>,
    /// Output format when `render` is true: "png" (default), "jpeg", "webp", "pdf" (vector PDF embedded resource), or "svg".
    #[serde(default)]
    format: ImageFormat,
    /// Optional scale factor in 1.0..=4.0 when `render` is true (default 2.0 for raster, 1.0 for vector PDF; ignored for SVG).
    #[serde(default)]
    scale: Option<f32>,
    /// Whether SVG output compacts paths and strips insignificant whitespace when `render` is true.
    #[serde(default)]
    compact: Option<bool>,
    /// Whether to apply hand-drawn sketch styling when `render` is true.
    #[serde(default)]
    sketch: Option<bool>,
    /// Whether to apply deterministic ingress repairs when `render` is true. Defaults to server config `defaultRepair` (true).
    #[serde(default)]
    repair: Option<bool>,
}

pub(crate) const CHART_SELECTION_PRINCIPLE: &str = "Pick the narrowest chart type whose visual encoding matches the user's question and data shape. Do not default to `bar` or `line` when a specialized chart (`waterfall`, `bullet`, `sankey`, `box_plot`, `gantt`, `stat`, etc.) fits directly.";

pub(crate) const COMMON_ENHANCEMENTS_NOTE: &str = "All charts support inline `theme` objects (`string | { extends?, ... }`), adaptive `dark_theme` (`@media (prefers-color-scheme: dark)`), `text_as_paths`, `animation` (`bool | { duration_ms?, stagger_ms?, easing? }`), `tooltip_show`, `texts` (annotations/source lines), `mark_points`, `compact` (20-30% smaller SVG), and `sketch` (hand-drawn look); cartesian/parallel charts support `axis_precision` (0-20), and `gauge` supports `value_precision` (0-20).";

#[derive(Serialize)]
pub(crate) struct SelectionGuideEntry {
    pub(crate) chart_type: &'static str,
    pub(crate) category: &'static str,
    pub(crate) best_used_for: &'static str,
    pub(crate) prefer_alternatives_when: &'static str,
    pub(crate) primary_data_keys: &'static [&'static str],
    pub(crate) key_options: &'static [&'static str],
    pub(crate) note: &'static str,
}

#[derive(Serialize)]
pub(crate) struct DisambiguationRule {
    pub(crate) topic: &'static str,
    pub(crate) chart_types: &'static [&'static str],
    pub(crate) rule: &'static str,
}

pub(crate) const CHART_SELECTION_GUIDE: &[SelectionGuideEntry] = &[
    SelectionGuideEntry {
        chart_type: "bar",
        category: "core",
        best_used_for: "Discrete category comparison, grouped series, stacked or 100% composition (`stack` / `stack_percent`), bar+line combos (`category: \"line\"`), lollipop (`bar_style: \"lollipop\"`), dumbbell range comparisons (`bar_style: \"dumbbell\"`), and error bars.",
        prefer_alternatives_when: "Use `horizontal_bar` when category labels are long or ranked; `waterfall` for running cumulative deltas; `histogram` for continuous value binning.",
        primary_data_keys: &["x_axis_data", "series_list"],
        key_options: &[
            "x_axis_data",
            "series_list",
            "bar_style",
            "stack",
            "stack_percent",
            "category",
            "error_bar",
        ],
        note: "Set `bar_style: \"lollipop\"` for stems + dots; `category: \"line\"` on a series for bar+line; `stack` for stacked bars.",
    },
    SelectionGuideEntry {
        chart_type: "horizontal_bar",
        category: "core",
        best_used_for: "Ranked top-N lists, leaderboards, survey bars, or categories with long labels where horizontal text reads cleanly; also supports `stack`, `stack_percent`, `lollipop`, and `dumbbell`.",
        prefer_alternatives_when: "Use `bar` for time-ordered buckets or bar+line combos; `bullet` when each metric needs its own scale, target marker, and threshold bands.",
        primary_data_keys: &["x_axis_data", "series_list"],
        key_options: &[
            "x_axis_data",
            "series_list",
            "bar_style",
            "radius",
            "stack",
            "stack_percent",
            "series_label_position",
        ],
        note: "Categories sit along the left axis; set `bar_style: \"dumbbell\"` with 2 series for connected range dots.",
    },
    SelectionGuideEntry {
        chart_type: "waterfall",
        category: "core",
        best_used_for: "Financial/budget bridges, revenue-to-profit breakdowns, and inventory deltas showing how positive and negative steps accumulate from start to subtotal/total (`[val, is_total]`).",
        prefer_alternatives_when: "Use stacked `bar` when comparing sub-parts of independent totals rather than sequential carry-over.",
        primary_data_keys: &["x_axis_data", "data"],
        key_options: &["x_axis_data", "data"],
        note: "Each entry in `data` is `[value, is_total]` where `is_total: true` draws a running subtotal/total bar.",
    },
    SelectionGuideEntry {
        chart_type: "polar_bar",
        category: "core",
        best_used_for: "Cyclical or radial comparisons (hours of day, compass/wind sectors, multi-goal concentric progress rings with `category_axis: \"radius\"` and `round_cap: true`).",
        prefer_alternatives_when: "Use `bar` when exact linear bar length comparison matters more than cyclical framing; `radar` for polygon profiles across disparate scales.",
        primary_data_keys: &["x_axis_data", "y_axis_configs", "series_list"],
        key_options: &[
            "x_axis_data",
            "y_axis_configs",
            "series_list",
            "category_axis",
            "round_cap",
        ],
        note: "Set `category_axis: \"radius\"` + `round_cap: true` for Apple-Watch-style concentric activity rings.",
    },
    SelectionGuideEntry {
        chart_type: "pie",
        category: "core",
        best_used_for: "Simple part-to-whole shares (`<= 6` slices), donut rings (`inner_radius > 0`), nested comparison rings (`ring`), and Nightingale rose magnitude slices (`rose_type: true`).",
        prefer_alternatives_when: "Use `bar` / `horizontal_bar` for >6 categories or tiny share differences; `treemap` / `sunburst` for deep multi-level hierarchies.",
        primary_data_keys: &["series_list"],
        key_options: &[
            "series_list",
            "rose_type",
            "inner_radius",
            "end_angle",
            "ring",
            "avoid_label_overlap",
        ],
        note: "Note `rose_type` defaults to `true`; set `rose_type: false` for proportional-angle pie/donut.",
    },
    SelectionGuideEntry {
        chart_type: "funnel",
        category: "core",
        best_used_for: "Monotonic stage-by-stage drop-off and conversion pipelines (impressions -> clicks -> signups -> paid orders, hiring stages).",
        prefer_alternatives_when: "Use `sankey` if stages branch or split across multiple paths; `bar` if stages do not represent a funnel sequence.",
        primary_data_keys: &["series_list"],
        key_options: &["series_list", "series_label_position", "sort"],
        note: "Each series represents one funnel stage; set `series_label_position: \"inside\"` or `\"right\"`.",
    },
    SelectionGuideEntry {
        chart_type: "line",
        category: "core",
        best_used_for: "Time-series trends, multi-series comparisons, area fills (`fill: true` / `series_fill`), step functions (`step`), confidence/min-max envelopes (`band`), error bars, and directly labelled before/after slope charts (`end_label`).",
        prefer_alternatives_when: "Use `bar` for sparse discrete buckets; `gantt` for task start/end durations; `scatter` when x-values are irregular unpaired measurements.",
        primary_data_keys: &["x_axis_data", "x_axis_values", "series_list"],
        key_options: &[
            "x_axis_data",
            "x_axis_values",
            "series_list",
            "series_fill",
            "step",
            "band",
            "axis_inverse",
            "end_label",
        ],
        note: "Use `x_axis_values` for numeric/date x axes (numbers on a time axis are unix seconds); `end_label: \"both\"` + `end_label_formatter` creates slope charts.",
    },
    SelectionGuideEntry {
        chart_type: "theme_river",
        category: "core",
        best_used_for: "Continuous stacked streamgraph showing how category volume and total share shift over ordered time periods (topic trends, traffic mix evolution).",
        prefer_alternatives_when: "Use `line` or stacked `bar` when exact baseline reading matters more than organic flow shape.",
        primary_data_keys: &["x_axis_data", "series_list"],
        key_options: &["x_axis_data", "series_list"],
        note: "Renders smooth symmetric stacked ribbons across `x_axis_data`.",
    },
    SelectionGuideEntry {
        chart_type: "calendar",
        category: "core",
        best_used_for: "Daily activity density over months or a full year (commit heatmaps, SLA incidents, habit/attendance streaks per date).",
        prefer_alternatives_when: "Use `heatmap` for non-date 2D matrices (e.g., hour x weekday); `timeline` for milestone cards.",
        primary_data_keys: &["start_date", "end_date", "data"],
        key_options: &["start_date", "end_date", "data", "cell_size", "cell_gap"],
        note: "Chart dimensions grow from `cell_size` and `cell_gap` rather than fixed `width`/`height`.",
    },
    SelectionGuideEntry {
        chart_type: "gantt",
        category: "core",
        best_used_for: "Project schedules, sprints, and task dependencies along a time (or numeric) axis, with optional `progress` bars, category colors, `now` marker, and point milestones (`end` omitted/equal).",
        prefer_alternatives_when: "Use `timeline` for narrative release roadmaps or incident postmortems without progress bars; `bar` for non-duration metrics.",
        primary_data_keys: &["tasks"],
        key_options: &["tasks", "now"],
        note: "Omit `end` (or set `end == start`) on a task to draw a diamond milestone marker.",
    },
    SelectionGuideEntry {
        chart_type: "timeline",
        category: "core",
        best_used_for: "Narrative roadmaps, quarterly product plans, company history milestones, and incident timelines grouping vertical event cards under horizontal period columns and `section` bands.",
        prefer_alternatives_when: "Use `gantt` for overlapping task duration bars and completion percentages; `calendar` for per-day density grids.",
        primary_data_keys: &["periods"],
        key_options: &["periods", "period_gap", "event_gap"],
        note: "Each period in `periods` has `label`, `events` (strings), optional `section` grouping, and `color`; height auto-fits when omitted.",
    },
    SelectionGuideEntry {
        chart_type: "candlestick",
        category: "core",
        best_used_for: "Financial OHLC market prices and volatility intervals over trading periods (`[open, close, lowest, highest]` per period).",
        prefer_alternatives_when: "Use `line` (`band`) for statistical confidence intervals or single-price series.",
        primary_data_keys: &["x_axis_data", "series_list"],
        key_options: &["x_axis_data", "series_list", "candlestick_style"],
        note: "`data` packs 4 numbers per category: open, close, lowest, highest.",
    },
    SelectionGuideEntry {
        chart_type: "scatter",
        category: "core",
        best_used_for: "Correlation between two numeric axes, 3-variable bubble charts (`bubble: true`), linear/polynomial regression fits (`regression`), marginal distributions (`marginal`), and 2D kernel density contours (`contour`).",
        prefer_alternatives_when: "Use `histogram` or `box_plot` for 1D distributions per category; `heatmap` when points are already aggregated into a regular grid.",
        primary_data_keys: &["series_list"],
        key_options: &["series_list", "bubble", "regression", "contour", "marginal"],
        note: "`series_list[].data` is a flat list of `[x, y, ...]` pairs (or `[x, y, size, ...]` triples when `bubble: true`).",
    },
    SelectionGuideEntry {
        chart_type: "histogram",
        category: "core",
        best_used_for: "Frequency or percentage distribution of a continuous raw sample binned automatically or by `bin_width` (latency distribution, age/score spread, overlaid series).",
        prefer_alternatives_when: "Use `bar` when data are already grouped into labels; `box_plot` to compare quartiles across many categories side by side.",
        primary_data_keys: &["series_list"],
        key_options: &["series_list", "bin_width", "x_axis_title"],
        note: "Pass raw numeric samples in `series_list[].data`; bins are computed automatically or via `bin_width`.",
    },
    SelectionGuideEntry {
        chart_type: "box_plot",
        category: "core",
        best_used_for: "Comparing statistical spread, median, quartiles, and outliers across categories using five-number summaries (`box_series`), mirrored kernel-density violin plots (`violin_series` / `box_style: \"violin\"`), or overlapping ridgeline density plots (`box_style: \"ridgeline\"`, `ridgeline_overlap`).",
        prefer_alternatives_when: "Use `histogram` for detailed single-distribution binning; `bar` (`dumbbell`) for simple two-point comparisons.",
        primary_data_keys: &["x_axis_data", "box_series", "violin_series"],
        key_options: &[
            "x_axis_data",
            "box_series",
            "violin_series",
            "box_style",
            "ridgeline_overlap",
        ],
        note: "Use `box_series` (`[min, q1, median, q3, max]`) for box plots, or `violin_series` with `box_style: \"violin\"` or `box_style: \"ridgeline\"` (`ridgeline_overlap` in `0.0..=1.0`, default `0.5`).",
    },
    SelectionGuideEntry {
        chart_type: "heatmap",
        category: "core",
        best_used_for: "2D matrix intensity, punch cards, cohort retention tables, correlation matrices, or hour-by-weekday patterns across two categorical axes (`x_axis_data` x `y_axis_data`).",
        prefer_alternatives_when: "Use `calendar` when one axis is continuous calendar dates; `table` when exact cell text/sparklines matter more than color intensity.",
        primary_data_keys: &["x_axis_data", "y_axis_data", "series"],
        key_options: &[
            "x_axis_data",
            "y_axis_data",
            "series",
            "thresholds",
            "symbol",
        ],
        note: "Data lives in `series.data` (not `series_list`); `symbol: \"circle\"` renders a punch card.",
    },
    SelectionGuideEntry {
        chart_type: "radar",
        category: "core",
        best_used_for: "Comparing 3-8 bounded multivariate attributes per entity (skill profiles, vendor scorecards, model evals across shared `indicators`).",
        prefer_alternatives_when: "Use `parallel` for >8 dimensions or vastly different unnormalized units; `horizontal_bar` when precise per-metric length comparison is required.",
        primary_data_keys: &["indicators", "series_list"],
        key_options: &["indicators", "series_list", "shape"],
        note: "Set `shape: \"circle\"` for concentric circular web.",
    },
    SelectionGuideEntry {
        chart_type: "parallel",
        category: "core",
        best_used_for: "High-dimensional multi-attribute comparison across independent axis scales (`price`, `weight`, `latency`, `rating` per item).",
        prefer_alternatives_when: "Use `radar` for compact closed-polygon profiles on normalized axes; `scatter` for two primary numeric variables.",
        primary_data_keys: &["x_axis_data", "series_list", "y_axis_configs"],
        key_options: &[
            "x_axis_data",
            "series_list",
            "y_axis_configs",
            "axis_precision",
        ],
        note: "Supports `y_axis_configs` per dimension and `axis_precision` (`0`-`20`).",
    },
    SelectionGuideEntry {
        chart_type: "stat",
        category: "core",
        best_used_for: "KPI executive summary cards laid out in a grid showing headline metric values, period-over-period `delta` badges, units, and optional inline `sparkline` trends.",
        prefer_alternatives_when: "Use `bullet` to benchmark metrics against targets and qualitative zones; `gauge` for a single dial progress indicator.",
        primary_data_keys: &["items"],
        key_options: &[
            "items",
            "columns",
            "sparkline_type",
            "value_formatter",
            "delta_formatter",
        ],
        note: "Each entry in `items` accepts `label`, `value` or `value_text`, `unit`, `delta`, `delta_label`, and `sparkline`; auto-fits height when omitted.",
    },
    SelectionGuideEntry {
        chart_type: "bullet",
        category: "core",
        best_used_for: "Dense KPI benchmark rows comparing current `value` against a `target` line and poor/fair/good background `ranges`, each row with its own scale.",
        prefer_alternatives_when: "Use `stat` for card grids with sparklines/deltas; `gauge` when a visual speedometer metaphor is explicitly desired.",
        primary_data_keys: &["bullets"],
        key_options: &["bullets", "label_show", "range_colors"],
        note: "Each entry in `bullets` has `name`, `value`, `target`, and `ranges`; fits multiple KPIs cleanly where one gauge would waste space.",
    },
    SelectionGuideEntry {
        chart_type: "gauge",
        category: "core",
        best_used_for: "Single-value capacity/SLA attainment dials (`gauge`), multi-segment threshold arcs (`thresholds`), or concentric activity rings (`multi_ring: true`).",
        prefer_alternatives_when: "Use `bullet` or `stat` when displaying 4+ KPIs cleanly without wasting space.",
        primary_data_keys: &["series_list", "min", "max"],
        key_options: &[
            "series_list",
            "thresholds",
            "multi_ring",
            "min",
            "max",
            "value_precision",
            "value_formatter",
        ],
        note: "`multi_ring: true` renders concentric progress rings for multiple series; `value_precision` (`0`-`20`) fixes decimal places (with trailing zeros) on series values.",
    },
    SelectionGuideEntry {
        chart_type: "table",
        category: "core",
        best_used_for: "Structured multi-column reports, financial sheets, styled status cells (`cell_styles`), and inline trend/bar sparklines (`sparklines`).",
        prefer_alternatives_when: "Use `heatmap` for pure numeric matrices; `stat` for large KPI summary numbers.",
        primary_data_keys: &["data"],
        key_options: &["data", "sparkline_type", "text_aligns", "cell_styles"],
        note: "First row of `data` is the header; any cell set to a `number[]` array renders an inline sparkline.",
    },
    SelectionGuideEntry {
        chart_type: "word_cloud",
        category: "core",
        best_used_for: "Emphasizing relative keyword, topic, or search-term weights via collision-free deterministic spiral text sizing.",
        prefer_alternatives_when: "Use `horizontal_bar` when exact frequency ranking and numeric values must be read accurately.",
        primary_data_keys: &["words"],
        key_options: &[
            "words",
            "min_font_size",
            "max_font_size",
            "rotation_angles",
            "seed",
        ],
        note: "Deterministic Archimedes spiral layout; pass `words: [{\"name\", \"value\"}]`.",
    },
    SelectionGuideEntry {
        chart_type: "treemap",
        category: "core",
        best_used_for: "Space-filling rectangular comparison of weighted leaf items and nested hierarchical groups (`series_data`), optimizing area readability for budgets, disk usage, or portfolio weights.",
        prefer_alternatives_when: "Use `sunburst` to emphasize parent-to-child ring depth; `pie` when there is only 1 flat level and `<= 6` slices.",
        primary_data_keys: &["series_data", "series_list"],
        key_options: &["series_data", "series_list"],
        note: "Use nested `series_data` (`{\"name\", \"value\", \"children\"}`) for hierarchical partitions.",
    },
    SelectionGuideEntry {
        chart_type: "sunburst",
        category: "core",
        best_used_for: "Multi-level hierarchical composition shown as concentric rings (`layout: \"sunburst\"`), rectangular icicle partitions (`layout: \"icicle\"`, `icicle_orient: \"top_down\" | \"bottom_up\"`), or CPU/memory flame graphs from folded call stacks (`folded`).",
        prefer_alternatives_when: "Use `treemap` when leaf area precision matters more than explicit depth levels; `tree` for topology without numeric weights.",
        primary_data_keys: &["series_data", "folded"],
        key_options: &[
            "series_data",
            "folded",
            "layout",
            "icicle_orient",
            "min_frame_width",
            "inner_radius",
        ],
        note: "Use `series_data` for concentric rings or icicles, or `layout: \"icicle\"` + `icicle_orient: \"bottom_up\"` + `folded` (`frame1;frame2 count` lines, mutually exclusive with `series_data`) for flame graphs.",
    },
    SelectionGuideEntry {
        chart_type: "venn",
        category: "core",
        best_used_for: "1–3 set area-proportional or equal-radius Venn diagrams showing set sizes and pairwise or 3-way intersections (`venn.js` `sets` + `value` format).",
        prefer_alternatives_when: "Use `bar` or `heatmap` when comparing more than 3 overlapping sets (validation rejects >3 distinct sets) or when exact multi-category counts matter more than circle area.",
        primary_data_keys: &["data"],
        key_options: &[
            "data",
            "proportional",
            "label_show",
            "fill_opacity",
            "stroke_width",
            "value_formatter",
        ],
        note: "Accepts 1–3 distinct sets in `data: [{\"sets\": [...], \"value\": n}]`; set `proportional: false` for equal-radius circles.",
    },
    SelectionGuideEntry {
        chart_type: "tree",
        category: "core",
        best_used_for: "Taxonomies, org charts, decision trees, and nested structure topology (`orthogonal` LR/RL/TB/BT or `radial`) without requiring quantitative area sizing.",
        prefer_alternatives_when: "Use `treemap` / `sunburst` when branch sizes encode quantities; `mermaid` (`mindmap`) for quick text-authored brainstorming maps.",
        primary_data_keys: &["series_data"],
        key_options: &["series_data", "layout", "orient"],
        note: "Supports `layout: \"orthogonal\"` (`orient`: `LR`/`RL`/`TB`/`BT`) or `layout: \"radial\"`.",
    },
    SelectionGuideEntry {
        chart_type: "sankey",
        category: "core",
        best_used_for: "Multi-stage conserved flow volumes (energy grids, budget allocation, user funnel branching, cloud cost attribution) from left to right or top to bottom.",
        prefer_alternatives_when: "Use `chord` for bidirectional/cyclic flows within one closed set of entities; `funnel` for strict linear conversion stages.",
        primary_data_keys: &["nodes", "links"],
        key_options: &["nodes", "links", "orient", "link_gradient"],
        note: "Nodes can be omitted and derived from `links`; supports `orient: \"vertical\"`.",
    },
    SelectionGuideEntry {
        chart_type: "chord",
        category: "core",
        best_used_for: "Bidirectional or cyclic interaction volumes among a closed ring of entities (inter-region trade, service-to-service traffic, migration pairs).",
        prefer_alternatives_when: "Use `sankey` for acyclic multi-stage pipelines; `graph` for sparse general networks without ring proportionality.",
        primary_data_keys: &["nodes", "links"],
        key_options: &["nodes", "links", "link_gradient"],
        note: "Arc lengths show entity volume while ribbons connect bidirectional pairs.",
    },
    SelectionGuideEntry {
        chart_type: "graph",
        category: "core",
        best_used_for: "Non-hierarchical entity networks, dependency clusters, and community topology using `force` or `circular` layout with weighted edges and `categories`.",
        prefer_alternatives_when: "Use `dot` / `mermaid` when deterministic layered hierarchy or labeled orthogonal routing is needed; `tree` for strict single-parent trees.",
        primary_data_keys: &["nodes", "links", "categories"],
        key_options: &["nodes", "links", "categories", "layout"],
        note: "Supports `layout: \"force\"` or `\"circular\"` and colored node `categories`.",
    },
    SelectionGuideEntry {
        chart_type: "map",
        category: "core",
        best_used_for: "Geographic choropleth shading by region value and/or geo scatter/bubble markers using built-in registered map names (`register_geo_json`) or inline `geo_json`.",
        prefer_alternatives_when: "Use `lines` to show origin-destination routes/flights; `bar` / `horizontal_bar` when geography itself carries no insight.",
        primary_data_keys: &["geo_json", "data", "points"],
        key_options: &[
            "geo_json",
            "data",
            "points",
            "point_label_show",
            "thresholds",
            "projection",
        ],
        note: "Pass a registered map name from `charts://maps` as `geo_json`; `points` overlays proportional geo scatter/bubbles.",
    },
    SelectionGuideEntry {
        chart_type: "lines",
        category: "core",
        best_used_for: "Origin-destination flows, logistics routes, or network arcs (`from` -> `to` weighted by `value`), either on a Cartesian plane or overlaid onto `geo_json` maps.",
        prefer_alternatives_when: "Use `map` for regional value shading without route lines; `sankey` / `chord` for non-spatial flows.",
        primary_data_keys: &["lines", "geo_json"],
        key_options: &["lines", "geo_json", "curveness", "projection"],
        note: "Supports optional registered map names from `charts://maps` as `geo_json` underlay.",
    },
    SelectionGuideEntry {
        chart_type: "multi",
        category: "core",
        best_used_for: "Composite dashboards combining heterogeneous child charts in vertical stacks (`gap`), aligned shared-x stacks (`align_plots`), 2D grids (`columns`), or explicit coordinates (`x`, `y`).",
        prefer_alternatives_when: "Use a single chart directly whenever only one chart is needed.",
        primary_data_keys: &["child_charts"],
        key_options: &["child_charts", "columns", "align_plots", "gap", "row_gap"],
        note: "Set `columns` + per-child `col_span` for CSS-grid-like dashboards, or explicit `x`/`y` / `align_plots`. For CJK text in `multi`, set `font_family` on each child chart.",
    },
    SelectionGuideEntry {
        chart_type: "mermaid",
        category: "diagram",
        best_used_for: "General software & technical docs: 26 canonical diagrams (including `journey`, `requirementDiagram`, and Mermaid C4) + 10 aliases (`flowchart`, `sequenceDiagram`, `stateDiagram-v2`, `classDiagram`, `erDiagram`, `mindmap`, `quadrantChart`, `gitGraph`, `journey`, `requirementDiagram`, `block-beta`, `architecture-beta`, `packet-beta`, `kanban`, `C4Context`..`C4Deployment`, plus lightweight chart adapters).",
        prefer_alternatives_when: "Use core JSON charts (`bar`, `line`, `pie`, `gantt`, `sankey`, `radar`, `treemap`, `timeline`) when you need rich axes, tooltips, formatters, or `MultiChart` precision; use `d2` for deep nested infra containers or `c4` for formal Structurizr C4 views.",
        primary_data_keys: &["source"],
        key_options: &[
            "source",
            "allow_links",
            "theme",
            "theme_variables",
            "font_family",
            "sketch",
        ],
        note: "Supports `themeVariables` and `look: handDrawn`. Prefer `validate_diagram` / `render_diagram(language=\"mermaid\")` (`allow_links` defaults to `false`).",
    },
    SelectionGuideEntry {
        chart_type: "d2",
        category: "diagram",
        best_used_for: "Modern declarative system architecture, nested multi-tier cloud/infrastructure containers, 21 semantic shapes (`cylinder`, `queue`, `cloud`, `person`), and mixed `sql_table` / `class` blocks with automatic styling.",
        prefer_alternatives_when: "Use `mermaid` when broad Markdown compatibility or sequence/state/gitGraph/kanban diagrams are needed; use `c4` for strict Structurizr C4 semantics.",
        primary_data_keys: &["source"],
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Pure-Rust D2 renderer supporting 21 shapes, crow's-foot arrowheads, dashed strokes, 3D stores, and style classes. Prefer `render_diagram(language=\"d2\")`.",
    },
    SelectionGuideEntry {
        chart_type: "c4",
        category: "diagram",
        best_used_for: "Multi-level C4 software architecture (`SystemContext`, `Container`, `Component`, `Dynamic`, `Deployment`) written in Structurizr DSL, Mermaid C4, or PlantUML C4 stdlib macros with deployment nesting and boundary legends.",
        prefer_alternatives_when: "Use `d2` or `mermaid` (`flowchart` / `architecture-beta`) for ad-hoc topology sketches without formal C4 element/view hierarchy.",
        primary_data_keys: &["source"],
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Supports Structurizr `workspace`, `C4Context`..`C4Deployment`, and PlantUML C4 stdlib macros (`allow_links` defaults to `false`).",
    },
    SelectionGuideEntry {
        chart_type: "dot",
        category: "diagram",
        best_used_for: "Complex directed graphs (`digraph`), undirected force/circular graphs (`graph` with `layout=neato|fdp|circo`), `rank=same` constraints, clustered dependency graphs, and `record`/`<table>` multi-port struct or hardware blocks.",
        prefer_alternatives_when: "Use `mermaid` or `d2` for clean software docs without fine-grained Graphviz rank/port control.",
        primary_data_keys: &["source"],
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Layered Sugiyama (`digraph`) & force/circular (`graph`, `layout=neato|fdp|circo`). Prefer `render_diagram(language=\"dot\")`.",
    },
    SelectionGuideEntry {
        chart_type: "dbml",
        category: "diagram",
        best_used_for: "Database schema ER diagrams authored directly in DBML (`Table`, `Ref`, `Enum`, `TableGroup`, `Project`) with keys, constraints, cardinality, and column types.",
        prefer_alternatives_when: "Use `mermaid` (`erDiagram`) for lightweight conceptual ER diagrams; `d2` (`sql_table`) when mixing DB tables with services/queues.",
        primary_data_keys: &["source"],
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Parses tables, PK/UK/FK indexes, enums, table groups, and schemas directly into an ER diagram SVG.",
    },
    SelectionGuideEntry {
        chart_type: "plantuml",
        category: "diagram",
        best_used_for: "Existing PlantUML specifications across the supported subset: `sequence`, `class`, modern `activity` (`if/while/fork`), `state`, `component`, `mindmap`, `WBS`, `gantt`, plus PlantUML C4.",
        prefer_alternatives_when: "Use `mermaid` for greenfield docs unless targeting PlantUML compatibility.",
        primary_data_keys: &["source"],
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Supports `@startuml`, `@startmindmap`, `@startwbs`, `@startgantt`, plus C4 stdlib macros (`!include <C4/C4_*>`).",
    },
    SelectionGuideEntry {
        chart_type: "wavedrom",
        category: "diagram",
        best_used_for: "Hardware engineering digital timing waveforms (`signal`: clocks, buses, edges, node annotations) and bit/register field layouts (`reg`: MSB/LSB lanes, bit ranges).",
        prefer_alternatives_when: "Do not use for general charts or software sequence diagrams (use `mermaid` `sequenceDiagram` for message timing).",
        primary_data_keys: &["source"],
        key_options: &["source", "theme", "font_family", "sketch"],
        note: "Accepts WaveDrom WaveJSON (`{ signal: [...] }` or `{ reg: [...] }`, including unquoted JS object keys and single quotes).",
    },
    SelectionGuideEntry {
        chart_type: "svgbob",
        category: "diagram",
        best_used_for: "Turning ASCII or Unicode box-and-arrow diagrams (`+--+`, `--->`, diamonds, cylinders, bridges) directly into clean vector SVG diagrams.",
        prefer_alternatives_when: "Use structured DSLs (`mermaid`, `d2`, `dot`) when authoring diagrams from scratch rather than preserving an ASCII layout.",
        primary_data_keys: &["source"],
        key_options: &["source", "theme", "font_family", "sketch"],
        note: "Converts ASCII boxes, Unicode box-drawing characters, intersections, and arrows into smooth crisp SVG paths.",
    },
];

pub(crate) const DISAMBIGUATION_RULES: &[DisambiguationRule] = &[
    DisambiguationRule {
        topic: "Core JSON charts vs mermaid chart adapters",
        chart_types: &[
            "mermaid", "pie", "gantt", "sankey", "radar", "treemap", "timeline", "bar", "line",
        ],
        rule: "`mermaid` supports lightweight `pie`, `gantt`, `sankey-beta`, `radar-beta`, `treemap-beta`, `timeline`, and `xychart-beta` syntax for quick Markdown portability. Prefer the dedicated core JSON charts (`pie`, `gantt`, `sankey`, `radar`, `treemap`, `timeline`, `bar`, `line`) whenever structured JSON validation, dual axes, tooltips, formatters, custom margins, themes, or `MultiChart` alignment are needed.",
    },
    DisambiguationRule {
        topic: "KPIs",
        chart_types: &["stat", "bullet", "gauge"],
        rule: "Use `stat` for executive card grids with deltas + sparklines; `bullet` for compact target + qualitative-band comparisons across many metrics; `gauge` for dial/progress-ring metaphors (1-3 metrics max).",
    },
    DisambiguationRule {
        topic: "Hierarchies",
        chart_types: &["treemap", "sunburst", "tree"],
        rule: "Use `treemap` for area-proportional leaf comparisons; `sunburst` when ring depth matters (or `layout: \"icicle\"` / `icicle_orient: \"bottom_up\"` + `folded` for icicle and flame graphs); `tree` for parent-child link structure without quantitative areas.",
    },
    DisambiguationRule {
        topic: "Set overlaps vs part-to-whole",
        chart_types: &["venn", "pie", "treemap", "heatmap"],
        rule: "Use `venn` when 1–3 sets overlap and shared intersections matter; use `pie` (`<= 6` slices) or `treemap` for mutually exclusive part-to-whole shares; use `heatmap` or `bar` when more than 3 sets intersect.",
    },
    DisambiguationRule {
        topic: "Flows & networks",
        chart_types: &["sankey", "chord", "graph", "lines"],
        rule: "Use `sankey` for left-to-right acyclic staged volumes; `chord` for bidirectional flows between members of one group; `graph` for general undirected/clustered topology; `lines` for spatial (`from` -> `to`) routes.",
    },
    DisambiguationRule {
        topic: "Distributions",
        chart_types: &["histogram", "box_plot", "scatter"],
        rule: "Use `histogram` to inspect the shape/bins of a continuous sample; `box_plot` (or `box_style: \"violin\"` / `box_style: \"ridgeline\"`) to compare summaries or kernel densities across multiple categories; `scatter` (with `regression`, `marginal`, `contour`) for relationships between two continuous variables.",
    },
    DisambiguationRule {
        topic: "Bars",
        chart_types: &["bar", "horizontal_bar", "waterfall", "polar_bar"],
        rule: "Use `horizontal_bar` when category names are long or ranked; `waterfall` when bars represent cumulative running sums; `polar_bar` for radial/cyclical data; `bar` (including `lollipop` / `dumbbell` / `stack_percent`) for standard discrete comparisons.",
    },
    DisambiguationRule {
        topic: "Diagrams",
        chart_types: &[
            "mermaid", "d2", "c4", "dot", "dbml", "plantuml", "wavedrom", "svgbob",
        ],
        rule: "Prefer `mermaid` as the default diagram language (widest coverage); switch to `d2` for nested infra/cloud containers with `sql_table`, `c4` for Structurizr/C4 architecture views, `dot` for Graphviz rank/port/undirected layout, `dbml` for DBML database schemas, `plantuml` for existing `@startuml` specs, `wavedrom` for hardware waveforms/registers, and `svgbob` for ASCII-art diagrams.",
    },
];

fn selection_guide_for(chart_type: &str) -> Option<&'static SelectionGuideEntry> {
    CHART_SELECTION_GUIDE
        .iter()
        .find(|entry| entry.chart_type == chart_type)
}

fn disambiguation_rules_for(chart_type: &str) -> Vec<&'static DisambiguationRule> {
    DISAMBIGUATION_RULES
        .iter()
        .filter(|rule| rule.chart_types.contains(&chart_type))
        .collect()
}

pub(crate) fn sorted_themes() -> Vec<String> {
    charts_rs::list_registered_themes()
}

pub(crate) fn loaded_fonts() -> Vec<String> {
    loaded_fonts_ordered()
}

pub(crate) fn cjk_font_hint(fonts: &[String]) -> String {
    let non_default: Vec<&str> = fonts
        .iter()
        .map(String::as_str)
        .filter(|f| !f.eq_ignore_ascii_case(charts_rs::DEFAULT_FONT_FAMILY))
        .collect();
    if non_default.is_empty() {
        format!(
            "Loaded fonts on this server: [{}]. Unregistered font names silently fall back to `{}`.",
            fonts.join(", "),
            charts_rs::DEFAULT_FONT_FAMILY
        )
    } else {
        format!(
            "Loaded fonts on this server: [{}]. For Chinese/CJK text, explicitly set `font_family` (e.g. `{}`); unregistered font names silently fall back to `{}`.",
            fonts.join(", "),
            non_default[0],
            charts_rs::DEFAULT_FONT_FAMILY
        )
    }
}

fn patch_theme_schema_prop(prop: &mut Map<String, Value>, themes: &[String]) {
    if let Some(one_of) = prop.get_mut("oneOf").and_then(|v| v.as_array_mut()) {
        for branch in one_of {
            let Some(branch_obj) = branch.as_object_mut() else {
                continue;
            };
            match branch_obj.get("type").and_then(|v| v.as_str()) {
                Some("string") => {
                    branch_obj.insert("enum".to_string(), json!(themes));
                }
                Some("object") => {
                    if let Some(extends_prop) = branch_obj
                        .get_mut("properties")
                        .and_then(|v| v.as_object_mut())
                        .and_then(|p| p.get_mut("extends"))
                        .and_then(|v| v.as_object_mut())
                    {
                        extends_prop.insert("enum".to_string(), json!(themes));
                    }
                }
                _ => {}
            }
        }
    } else {
        prop.insert("enum".to_string(), json!(themes));
    }
}

fn patch_schema_with_runtime(
    schema: &mut Value,
    chart_type: &str,
    themes: &[String],
    fonts: &[String],
    registered_maps: &[maps::MapInfo],
) {
    let Some(props) = schema.get_mut("properties").and_then(|v| v.as_object_mut()) else {
        return;
    };

    if let Some(theme_prop) = props.get_mut("theme").and_then(|v| v.as_object_mut()) {
        patch_theme_schema_prop(theme_prop, themes);
    }
    if let Some(dark_theme_prop) = props.get_mut("dark_theme").and_then(|v| v.as_object_mut()) {
        patch_theme_schema_prop(dark_theme_prop, themes);
    }

    if let Some(font_prop) = props.get_mut("font_family").and_then(|v| v.as_object_mut()) {
        font_prop.insert("enum".to_string(), json!(fonts));
        let existing_desc = font_prop
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let hint = cjk_font_hint(fonts);
        let new_desc = if existing_desc.is_empty() {
            hint
        } else {
            format!("{existing_desc} {hint}")
        };
        font_prop.insert("description".to_string(), Value::String(new_desc));
    } else if chart_type != "multi" && !chart_type.is_empty() {
        // Essential schemas omit `font_family`, so inject it with loaded server fonts
        // so models always discover CJK font options without fetching `Full`.
        props.insert(
            "font_family".to_string(),
            json!({
                "type": "string",
                "default": charts_rs::DEFAULT_FONT_FAMILY,
                "enum": fonts,
                "description": cjk_font_hint(fonts),
            }),
        );
    }

    if matches!(chart_type, "map" | "lines")
        && let Some(geo_prop) = props.get_mut("geo_json").and_then(|v| v.as_object_mut())
    {
        let map_names: Vec<&str> = registered_maps.iter().map(|m| m.name.as_str()).collect();
        let existing_desc = geo_prop
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let note = if map_names.is_empty() {
            "No named maps are currently registered on this server; pass a GeoJSON object."
                .to_string()
        } else {
            format!(
                "Registered named maps on this server (pass as string): [{}]. See `registered_maps` for region names.",
                map_names.join(", ")
            )
        };
        let new_desc = if existing_desc.is_empty() {
            note
        } else {
            format!("{existing_desc} {note}")
        };
        geo_prop.insert("description".to_string(), Value::String(new_desc));
    }

    if chart_type == "multi"
        && let Some(children_prop) = props
            .get_mut("child_charts")
            .and_then(|v| v.as_object_mut())
        && let Some(items) = children_prop
            .get_mut("items")
            .and_then(|v| v.as_object_mut())
        && let Some(one_of) = items.get_mut("oneOf").and_then(|v| v.as_array_mut())
    {
        for branch in one_of {
            patch_schema_with_runtime(branch, "", themes, fonts, registered_maps);
        }
    }
}

fn summarize_example(item: &ExampleItem) -> Value {
    json!({
        "id": item.id,
        "chart_type": item.chart_type,
        "diagram_type": item.diagram_type,
        "title_en": item.label_en,
        "title_zh": item.label_zh,
        "hint_en": item.hint_en,
        "hint_zh": item.hint_zh,
        "options": item.options,
    })
}

fn build_list_chart_types_payload() -> Value {
    maps::init_builtin_maps();
    let themes = sorted_themes();
    let fonts = loaded_fonts();
    let registered_maps = maps::list_maps();
    let caps = charts_rs::mermaid_capabilities();
    let diagram_langs = charts_rs::list_diagram_languages();
    let source_formats = charts_rs::list_source_formats();
    let limits = must_new_render_limits();

    json!({
        "chart_types": charts_rs::chart_catalog(),
        "diagram_languages": diagram_langs,
        "source_formats": source_formats,
        "selection_principle": CHART_SELECTION_PRINCIPLE,
        "common_enhancements": COMMON_ENHANCEMENTS_NOTE,
        "selection_and_variant_guide": CHART_SELECTION_GUIDE,
        "disambiguation_rules": DISAMBIGUATION_RULES,
        "self_correction_loop": "Call validate_chart (or validate_diagram) -> apply returned suggestion / expected / line fixes -> retry render_chart (or render_diagram).",
        "runtime": {
            "output_formats": ["png", "jpeg", "webp", "pdf", "svg"],
            "themes": themes,
            "fonts": fonts,
            "font_hint": cjk_font_hint(&fonts),
            "maps": registered_maps,
            "mermaid": {
                "supported_diagrams": caps.supported_diagrams,
                "diagram_aliases": caps.diagram_aliases,
                "unsupported_diagrams": caps.unsupported_diagrams,
                "allow_links_default": false,
                "limitations": caps.limitations,
            },
            "dot": {
                "supported_graphs": ["digraph", "graph"],
                "layouts": ["dot", "neato", "fdp", "circo"],
                "allow_links_default": false,
            },
            "limits": {
                "max_json_bytes": limits.max_json_bytes,
                "max_canvas_side": limits.max_canvas_side,
                "max_data_points": limits.max_data_points,
                "max_diagram_source": limits.max_diagram_source,
                "max_mermaid_source": limits.max_mermaid_source,
                "max_dot_source": limits.max_dot_source,
                "max_dbml_source": limits.max_dbml_source,
                "max_wavedrom_source": limits.max_wavedrom_source,
                "max_svgbob_source": limits.max_svgbob_source,
                "max_plantuml_source": limits.max_plantuml_source,
                "max_c4_source": limits.max_c4_source,
                "max_d2_source": limits.max_d2_source,
                "max_nodes": limits.max_nodes,
                "max_edges": limits.max_edges,
                "max_nesting_depth": limits.max_nesting_depth,
                "max_layout_work": limits.max_layout_work,
                "max_svg_bytes": limits.max_svg_bytes,
            }
        }
    })
}

fn build_enriched_schema(
    chart_type: ChartType,
    level: SchemaLevel,
    diagram_type: Option<&str>,
) -> Result<Value, String> {
    maps::init_builtin_maps();
    let name = chart_type.as_str();
    let mut schema = charts_rs::chart_json_schema_with(name, level).map_err(|e| e.to_string())?;
    let themes = sorted_themes();
    let fonts = loaded_fonts();
    let registered_maps = maps::list_maps();

    patch_schema_with_runtime(&mut schema, name, &themes, &fonts, &registered_maps);

    let examples_list: Vec<Value> = if name == "mermaid" {
        if let Some(diag) = diagram_type.map(str::trim).filter(|s| !s.is_empty()) {
            examples::examples_for_mermaid_diagram(diag)
                .into_iter()
                .map(summarize_example)
                .collect()
        } else {
            examples::all_mermaid_examples()
                .into_iter()
                .map(summarize_example)
                .collect()
        }
    } else {
        examples::examples_for_chart_type(name)
            .into_iter()
            .map(summarize_example)
            .collect()
    };

    let mut payload = json!({
        "chart_type": name,
        "schema_level": match level {
            SchemaLevel::Essential => "essential",
            SchemaLevel::Full => "full",
            _ => "other",
        },
        "schema": schema,
        "runtime": {
            "output_formats": ["png", "jpeg", "webp", "pdf", "svg"],
            "themes": themes,
            "fonts": fonts,
            "font_hint": cjk_font_hint(&fonts),
        },
        "examples": examples_list,
    });

    if let Some(obj) = payload.as_object_mut() {
        if let Some(guide) = selection_guide_for(name) {
            obj.insert("selection_guide".to_string(), json!(guide));
        }
        let rules = disambiguation_rules_for(name);
        if !rules.is_empty() {
            obj.insert("disambiguation_rules".to_string(), json!(rules));
        }
        if matches!(name, "map" | "lines") {
            obj.insert("registered_maps".to_string(), json!(registered_maps));
        }
        if name == "mermaid" {
            let caps = charts_rs::mermaid_capabilities();
            obj.insert(
                "mermaid_capabilities".to_string(),
                json!({
                    "supported_diagrams": caps.supported_diagrams,
                    "diagram_aliases": caps.diagram_aliases,
                    "unsupported_diagrams": caps.unsupported_diagrams,
                    "v11_shapes": caps.v11_shapes,
                    "init_config_keys": caps.init_config_keys,
                    "features": caps.features,
                    "limitations": caps.limitations,
                    "allow_links_default": false,
                }),
            );
            if let Some(diag) = diagram_type.map(str::trim).filter(|s| !s.is_empty()) {
                let canonical = examples::canonical_mermaid_diagram(diag);
                obj.insert("requested_diagram_type".to_string(), json!(canonical));
            }
        }
        if is_diagram_chart_type(name)
            && let Some(lang_info) = charts_rs::list_diagram_languages()
                .into_iter()
                .find(|info| info.slug == name)
        {
            obj.insert("diagram_capabilities".to_string(), json!(lang_info));
        }
        if name == "dot" {
            obj.insert(
                "dot_capabilities".to_string(),
                json!({
                    "supported_graphs": ["digraph", "graph"],
                    "layouts": ["dot", "neato", "fdp", "circo"],
                    "features": [
                        "directed layered Sugiyama layout (digraph) with rankdir, rank=same, and nested subgraph clusters",
                        "record / Mrecord and HTML-like <table> node shapes with :port anchors",
                        "undirected force & circular layouts (graph, layout=neato|fdp|circo)",
                        "orthogonal, spline, and polyline edge routing; constraint=false cross edges",
                        "optional hand-drawn sketch styling (`sketch`)"
                    ],
                    "allow_links_default": false,
                }),
            );
        }
    }

    Ok(payload)
}

fn validate_with_warnings_with_fonts(
    chart_type: &str,
    options: &Value,
    limits: &RenderLimits,
    loaded_fonts: &[String],
) -> Result<(Vec<ValidationIssue>, Vec<String>), String> {
    maps::init_builtin_maps();
    let issues = charts_rs::validate_chart_json_with_limits(chart_type, options, limits)
        .map_err(|e| e.to_string())?;
    let warnings = collect_font_warnings_with_fonts(options, loaded_fonts);
    Ok((issues, warnings))
}

fn format_validation_error_payload(
    chart_type: &str,
    issues: &[ValidationIssue],
    warnings: &[String],
) -> String {
    serde_json::to_string_pretty(&json!({
        "valid": false,
        "chart_type": chart_type,
        "issue_count": issues.len(),
        "issues": issues,
        "warnings": warnings,
    }))
    .unwrap_or_else(|_| "validation failed".to_string())
}

fn format_render_success_blocks(
    chart_type: &str,
    format: FormatType,
    data: &[u8],
    warnings: &[String],
    report: &NormalizationReport,
) -> Vec<ContentBlock> {
    match format {
        FormatType::Svg => {
            let mut blocks = vec![ContentBlock::text(
                String::from_utf8_lossy(data).to_string(),
            )];
            if !warnings.is_empty()
                || !report.applied_fixes.is_empty()
                || report.auto_font.is_some()
            {
                let mut meta = Map::new();
                meta.insert("chart_type".to_string(), json!(chart_type));
                if !report.applied_fixes.is_empty() {
                    meta.insert(
                        "applied_fixes_count".to_string(),
                        json!(report.applied_fix_count()),
                    );
                    meta.insert("applied_fixes".to_string(), json!(report.applied_fixes));
                }
                if let Some(ref font) = report.auto_font {
                    meta.insert("auto_font".to_string(), json!(font));
                }
                if !warnings.is_empty() {
                    meta.insert("warnings".to_string(), json!(warnings));
                }
                blocks.push(ContentBlock::text(
                    serde_json::to_string_pretty(&Value::Object(meta)).unwrap_or_default(),
                ));
            }
            blocks
        }
        FormatType::Pdf => {
            let mut summary = format!(
                "Rendered the {chart_type} chart as {} ({} bytes).",
                format.mime(),
                data.len()
            );
            if let Some(ref font) = report.auto_font {
                summary.push_str(&format!("\nAuto-selected CJK font: {font}"));
            }
            if !report.applied_fixes.is_empty() {
                summary.push_str(&format!(
                    "\nApplied fixes ({}):",
                    report.applied_fixes.len()
                ));
                for fix in &report.applied_fixes {
                    summary.push_str(&format!("\n- {}: {}", fix.code, fix.message));
                }
            }
            if !warnings.is_empty() {
                summary.push_str("\nWarnings:\n- ");
                summary.push_str(&warnings.join("\n- "));
            }
            vec![
                ContentBlock::resource(
                    ResourceContents::blob(
                        STANDARD.encode(data),
                        format!("charts://rendered/{chart_type}.pdf"),
                    )
                    .with_mime_type(format.mime()),
                ),
                ContentBlock::text(summary),
            ]
        }
        _ => {
            let mut summary = format!(
                "Rendered the {chart_type} chart as {} ({} bytes).",
                format.mime(),
                data.len()
            );
            if let Some(ref font) = report.auto_font {
                summary.push_str(&format!("\nAuto-selected CJK font: {font}"));
            }
            if !report.applied_fixes.is_empty() {
                summary.push_str(&format!(
                    "\nApplied fixes ({}):",
                    report.applied_fixes.len()
                ));
                for fix in &report.applied_fixes {
                    summary.push_str(&format!("\n- {}: {}", fix.code, fix.message));
                }
            }
            if !warnings.is_empty() {
                summary.push_str("\nWarnings:\n- ");
                summary.push_str(&warnings.join("\n- "));
            }
            vec![
                ContentBlock::image(STANDARD.encode(data), format.mime()),
                ContentBlock::text(summary),
            ]
        }
    }
}

struct McpRenderOptions {
    format: FormatType,
    scale_override: Option<f32>,
    limits: RenderLimits,
    extra_warnings: Vec<String>,
    report: NormalizationReport,
    loaded_fonts: Vec<String>,
    watermark: WatermarkConfig,
    norm_env: NormalizeEnv,
}

async fn render_validated_options_with_metadata(
    chart_type: &str,
    mut options: Value,
    opts: McpRenderOptions,
) -> Result<CallToolResult, ErrorData> {
    let McpRenderOptions {
        format,
        scale_override,
        limits,
        extra_warnings,
        report,
        loaded_fonts,
        watermark,
        norm_env,
    } = opts;
    let body_scale = match extract_and_strip_scale(&mut options) {
        Ok(s) => s,
        Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
    };
    let default_scale = if matches!(format, FormatType::Svg | FormatType::Pdf) {
        1.0
    } else {
        DEFAULT_MCP_SCALE
    };
    let scale = match scale_override {
        Some(s) => match validate_scale(s) {
            Ok(valid) => valid,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        },
        None => body_scale.unwrap_or(default_scale),
    };

    let (issues, mut warnings) = match norm_env
        .scope(|| validate_with_warnings_with_fonts(chart_type, &options, &limits, &loaded_fonts))
    {
        Ok(res) => res,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    for extra in extra_warnings {
        if !warnings.contains(&extra) {
            warnings.push(extra);
        }
    }
    if !issues.is_empty() {
        return Ok(CallToolResult::error(vec![ContentBlock::text(
            format_validation_error_payload(chart_type, &issues, &warnings),
        )]));
    }

    let quality: u8 = options
        .get("quality")
        .and_then(|v| v.as_u64())
        .map(|v| v.min(100) as u8)
        .unwrap_or(0);

    let data = if matches!(format, FormatType::Svg) {
        let mut svg = match norm_env
            .scope(|| charts_rs::render_chart_from_value_with_limits(chart_type, &options, &limits))
        {
            Ok(svg) => svg,
            Err(e) => return Err(ErrorData::internal_error(e.to_string(), None)),
        };
        if watermark.enabled {
            svg = norm_env.scope(|| crate::watermark::apply_watermark(&svg, &watermark.text));
        }
        match norm_env.scope(|| encode_svg_owned(svg, format, quality, scale, &limits)) {
            Ok(bytes) => bytes,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        }
    } else {
        let chart_type_owned = chart_type.to_string();
        let rendered = tokio::task::spawn_blocking(move || {
            norm_env.scope(|| {
                let mut svg = charts_rs::render_chart_from_value_with_limits(
                    &chart_type_owned,
                    &options,
                    &limits,
                )
                .map_err(|e| e.to_string())?;
                if watermark.enabled {
                    svg = crate::watermark::apply_watermark(&svg, &watermark.text);
                }
                encode_svg_owned(svg, format, quality, scale, &limits).map_err(|e| e.message)
            })
        })
        .await;

        match rendered {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(msg)) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
            Err(join_err) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                    "render task failed: {join_err}"
                ))]));
            }
        }
    };

    Ok(CallToolResult::success(format_render_success_blocks(
        chart_type, format, &data, &warnings, &report,
    )))
}

fn format_report_success_blocks(
    format: FormatType,
    data: &[u8],
    page_count: usize,
    applied_fixes: usize,
    auto_font: Option<&str>,
) -> Vec<ContentBlock> {
    match format {
        FormatType::Svg => {
            let mut blocks = vec![ContentBlock::text(
                String::from_utf8_lossy(data).to_string(),
            )];
            if applied_fixes > 0 || auto_font.is_some() {
                let mut meta = Map::new();
                meta.insert("chart_type".to_string(), json!("markdown_report"));
                if applied_fixes > 0 {
                    meta.insert("applied_fixes_count".to_string(), json!(applied_fixes));
                }
                if let Some(font) = auto_font {
                    meta.insert("auto_font".to_string(), json!(font));
                }
                blocks.push(ContentBlock::text(
                    serde_json::to_string_pretty(&Value::Object(meta)).unwrap_or_default(),
                ));
            }
            blocks
        }
        FormatType::Pdf => {
            let mut summary = format!(
                "Rendered the markdown_report ({} page(s)) as {} ({} bytes).",
                page_count,
                format.mime(),
                data.len()
            );
            if let Some(font) = auto_font {
                summary.push_str(&format!("\nAuto-selected CJK font: {font}"));
            }
            if applied_fixes > 0 {
                summary.push_str(&format!("\nApplied fixes: {applied_fixes}"));
            }
            vec![
                ContentBlock::resource(
                    ResourceContents::blob(
                        STANDARD.encode(data),
                        "charts://rendered/markdown_report.pdf",
                    )
                    .with_mime_type(format.mime()),
                ),
                ContentBlock::text(summary),
            ]
        }
        _ => {
            let mut summary = format!(
                "Rendered the markdown_report as {} ({} bytes).",
                format.mime(),
                data.len()
            );
            if let Some(font) = auto_font {
                summary.push_str(&format!("\nAuto-selected CJK font: {font}"));
            }
            if applied_fixes > 0 {
                summary.push_str(&format!("\nApplied fixes: {applied_fixes}"));
            }
            vec![
                ContentBlock::image(STANDARD.encode(data), format.mime()),
                ContentBlock::text(summary),
            ]
        }
    }
}

fn resolve_mcp_scale(
    format: FormatType,
    scale_override: Option<f32>,
    body_scale: Option<f32>,
) -> Result<f32, CallToolResult> {
    let default_scale = if matches!(format, FormatType::Svg | FormatType::Pdf) {
        1.0
    } else {
        DEFAULT_MCP_SCALE
    };
    match scale_override {
        Some(s) => validate_scale(s)
            .map_err(|err| CallToolResult::error(vec![ContentBlock::text(err.message)])),
        None => Ok(body_scale.unwrap_or(default_scale)),
    }
}

fn short_link_tool_result(
    created: CreateShortLinkResponse,
    alt_text: &str,
    applied_fixes_override: Option<usize>,
) -> CallToolResult {
    let applied_fixes = applied_fixes_override
        .map(|n| n.max(created.applied_fixes))
        .unwrap_or(created.applied_fixes);
    let safe_alt = alt_text
        .replace(['[', ']', '\n', '\r'], " ")
        .trim()
        .to_string();
    let alt = if safe_alt.is_empty() {
        "chart".to_string()
    } else {
        safe_alt
    };
    let markdown_image = format!("![{alt}]({})", created.url);
    let mut payload = json!({
        "id": created.id,
        "url": created.url,
        "path": created.path,
        "format": created.format,
        "scale": created.scale,
        "ttl": created.ttl,
        "expires_at": created.expires_at,
        "markdown_image": markdown_image,
        "applied_fixes": applied_fixes,
        "watermarked": created.watermarked,
        "expose_meta": created.expose_meta,
        "signed_read": created.signed_read,
        "revision": created.revision,
        "is_fixed": created.is_fixed,
    });
    if let Some(updated) = created.updated
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("updated".to_string(), Value::Bool(updated));
    }
    if let Some(wm) = created.watermark_text
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("watermark_text".to_string(), Value::String(wm));
    }
    if let Some(font) = created.auto_font
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("auto_font".to_string(), Value::String(font));
    }
    CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string_pretty(&payload).unwrap_or_default(),
    )])
}

fn static_resources() -> Vec<Resource> {
    vec![
        Resource::new("charts://themes", "themes")
            .with_title("Chart Themes")
            .with_description("Sorted list of built-in and custom registered theme names.")
            .with_mime_type("application/json"),
        Resource::new("charts://fonts", "fonts")
            .with_title("Loaded Font Families")
            .with_description("Font families loaded on this server (plus CJK fallback hint).")
            .with_mime_type("application/json"),
        Resource::new("charts://maps", "maps")
            .with_title("Registered GeoJSON Maps")
            .with_description(
                "Pre-registered named maps and their region names for `map` and `lines` charts.",
            )
            .with_mime_type("application/json"),
        Resource::new("charts://diagrams", "diagram_languages")
            .with_title("Diagram Languages")
            .with_description(
                "All 8 pure-Rust diagram languages (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`), aliases, capabilities, and minimal examples.",
            )
            .with_mime_type("application/json"),
        Resource::new("charts://sources", "source_formats")
            .with_title("Source-Format Transpilers")
            .with_description(
                "All 10 deterministic source-format transpilers (`sql_ddl`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `markdown_outline`, `json`, `cargo_metadata`, `go_mod_graph`, `package_lock`).",
            )
            .with_mime_type("application/json"),
        Resource::new("charts://mermaid/capabilities", "mermaid_capabilities")
            .with_title("Mermaid Capabilities")
            .with_description(
                "Supported diagrams, aliases, unsupported diagrams, v11 shapes, init config keys, and limitations.",
            )
            .with_mime_type("application/json"),
        Resource::new("charts://selection-guide", "selection_guide")
            .with_title("Chart Selection & Disambiguation Guide")
            .with_description(
                "Selection principle, all 33 core chart types + 8 diagram DSLs with alternatives, primary data keys, cross-chart options, and 8 disambiguation rules.",
            )
            .with_mime_type("application/json"),
        Resource::new("charts://llms.txt", "llms_txt")
            .with_title("Service LLM Guide (llms.txt)")
            .with_description(
                "Concise HTTP API, MCP usage, live capabilities, selection guide, minimal examples, and diagram/source specs (mirrors GET /llms.txt).",
            )
            .with_mime_type("text/markdown"),
        Resource::new("charts://llms-full.txt", "llms_full_txt")
            .with_title("Full Service & Chart Reference (llms-full.txt)")
            .with_description(
                "Complete Markdown manual with full JSON option tables for all 41 chart types and all curated examples (mirrors GET /llms-full.txt).",
            )
            .with_mime_type("text/markdown"),
    ]
}

fn static_resource_templates() -> Vec<ResourceTemplate> {
    vec![
        ResourceTemplate::new("charts://examples/{type}", "chart_examples")
            .with_title("Chart Examples by Type")
            .with_description(
                "Verified JSON examples (including variants) for a chart type from `list_chart_types`.",
            )
            .with_mime_type("application/json"),
        ResourceTemplate::new("charts://examples/mermaid/{diagram}", "mermaid_example")
            .with_title("Mermaid Example by Diagram Type")
            .with_description(
                "Verified JSON example for a Mermaid diagram type (e.g. flowchart, sequenceDiagram, erDiagram).",
            )
            .with_mime_type("application/json"),
    ]
}

fn static_resource_cache_key(uri: &str) -> Option<&'static str> {
    match uri {
        "charts://llms.txt" => Some("charts://llms.txt"),
        "charts://llms-full.txt" => Some("charts://llms-full.txt"),
        "charts://themes" => Some("charts://themes"),
        "charts://fonts" => Some("charts://fonts"),
        "charts://maps" => Some("charts://maps"),
        "charts://diagrams" => Some("charts://diagrams"),
        "charts://sources" => Some("charts://sources"),
        "charts://mermaid/capabilities" => Some("charts://mermaid/capabilities"),
        "charts://selection-guide" => Some("charts://selection-guide"),
        _ => None,
    }
}

type ResourceCache = OnceLock<RwLock<HashMap<&'static str, (u64, String, &'static str)>>>;
type ListTypesCache = OnceLock<RwLock<Option<(u64, String)>>>;
type SchemaCache = OnceLock<RwLock<HashMap<(ChartType, bool), (u64, String)>>>;

fn static_resource_cache() -> &'static RwLock<HashMap<&'static str, (u64, String, &'static str)>> {
    static CACHE: ResourceCache = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn read_resource_content_uncached(uri: &str) -> Result<(String, &'static str), ErrorData> {
    match uri {
        "charts://llms.txt" => Ok((llms::render_llms_txt(), "text/markdown; charset=utf-8")),
        "charts://llms-full.txt" => {
            Ok((llms::render_llms_full_txt(), "text/markdown; charset=utf-8"))
        }
        _ => {
            let value = read_resource_value(uri)?;
            let text = serde_json::to_string_pretty(&value).unwrap_or_default();
            Ok((text, "application/json"))
        }
    }
}

fn read_resource_content(uri: &str) -> Result<(String, &'static str), ErrorData> {
    let epoch = cache::runtime_epoch();
    if let Some(static_uri) = static_resource_cache_key(uri)
        && let Some((cached_epoch, text, mime)) = static_resource_cache().read().get(static_uri)
        && *cached_epoch == epoch
    {
        return Ok((text.clone(), *mime));
    }

    let result = read_resource_content_uncached(uri)?;

    if let Some(static_uri) = static_resource_cache_key(uri) {
        static_resource_cache()
            .write()
            .insert(static_uri, (epoch, result.0.clone(), result.1));
    }
    Ok(result)
}

fn read_resource_value(uri: &str) -> Result<Value, ErrorData> {
    match uri {
        "charts://themes" => Ok(json!({ "themes": sorted_themes() })),
        "charts://fonts" => {
            let fonts = loaded_fonts();
            Ok(json!({
                "fonts": fonts,
                "default": charts_rs::DEFAULT_FONT_FAMILY,
                "hint": cjk_font_hint(&fonts),
            }))
        }
        "charts://maps" => {
            maps::init_builtin_maps();
            Ok(json!({ "maps": maps::list_maps() }))
        }
        "charts://diagrams" => Ok(json!({
            "diagram_languages": charts_rs::list_diagram_languages(),
        })),
        "charts://sources" => Ok(json!({
            "source_formats": charts_rs::list_source_formats(),
        })),
        "charts://mermaid/capabilities" => {
            let caps = charts_rs::mermaid_capabilities();
            Ok(json!({
                "supported_diagrams": caps.supported_diagrams,
                "diagram_aliases": caps.diagram_aliases,
                "unsupported_diagrams": caps.unsupported_diagrams,
                "v11_shapes": caps.v11_shapes,
                "init_config_keys": caps.init_config_keys,
                "features": caps.features,
                "limitations": caps.limitations,
                "allow_links_default": false,
            }))
        }
        "charts://selection-guide" => {
            let core_charts: Vec<&SelectionGuideEntry> = CHART_SELECTION_GUIDE
                .iter()
                .filter(|entry| entry.category == "core")
                .collect();
            let diagram_languages: Vec<&SelectionGuideEntry> = CHART_SELECTION_GUIDE
                .iter()
                .filter(|entry| entry.category == "diagram")
                .collect();
            Ok(json!({
                "selection_principle": CHART_SELECTION_PRINCIPLE,
                "common_enhancements": COMMON_ENHANCEMENTS_NOTE,
                "core_charts": core_charts,
                "diagram_languages": diagram_languages,
                "disambiguation_rules": DISAMBIGUATION_RULES,
            }))
        }
        _ if uri.starts_with("charts://examples/mermaid/") => {
            let diagram = &uri["charts://examples/mermaid/".len()..];
            let Some(item) = examples::example_for_mermaid_diagram(diagram) else {
                return Err(ErrorData::resource_not_found(
                    format!("unknown mermaid diagram type: {diagram}"),
                    None,
                ));
            };
            Ok(summarize_example(item))
        }
        _ if uri.starts_with("charts://examples/") => {
            let raw_type = &uri["charts://examples/".len()..];
            if raw_type.trim().is_empty() {
                return Err(ErrorData::resource_not_found(
                    "chart type must not be empty",
                    None,
                ));
            }
            let canonical = normalize_chart_type(raw_type);
            let items: Vec<Value> = examples::examples_for_chart_type(canonical)
                .into_iter()
                .map(summarize_example)
                .collect();
            if items.is_empty() {
                let catalog_example = charts_rs::chart_example(canonical).ok().flatten();
                let Some(example) = catalog_example else {
                    return Err(ErrorData::resource_not_found(
                        format!("unknown chart type: {raw_type}"),
                        None,
                    ));
                };
                return Ok(json!({ "chart_type": canonical, "examples": [example] }));
            }
            Ok(json!({ "chart_type": canonical, "examples": items }))
        }
        _ => Err(ErrorData::resource_not_found(
            format!("unknown resource URI: {uri}"),
            None,
        )),
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct McpRequestContext {
    pub tier: AuthTier,
    pub origin: Option<String>,
}

#[derive(Clone)]
struct McpHttpState {
    pro_keys: Arc<ProKeyService>,
    rate_limiter: Arc<RateLimiter>,
}

fn extract_mcp_request_context(ext: &rmcp::model::Extensions) -> McpRequestContext {
    ext.get::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<McpRequestContext>())
        .cloned()
        .unwrap_or_default()
}

fn default_memory_short_links() -> Arc<ShortLinkService> {
    let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(256));
    Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()))
}

#[derive(Clone)]
pub struct ChartServer {
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    normalize_env: NormalizeEnv,
    watermark: WatermarkConfig,
}

impl Default for ChartServer {
    fn default() -> Self {
        Self::new(NormalizeEnv::Runtime, must_new_watermark_config())
    }
}

impl std::fmt::Debug for ChartServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChartServer").finish()
    }
}

struct McpShortLinkRequest {
    short_link_id: Option<String>,
    value: Value,
    format: FormatType,
    scale: f32,
    limits: RenderLimits,
    repair_override: Option<bool>,
    ttl: Option<u64>,
    signed_read: Option<bool>,
    custom_watermark_text: Option<String>,
}

impl ChartServer {
    pub(crate) fn new(normalize_env: NormalizeEnv, watermark: WatermarkConfig) -> Self {
        Self::new_with_services(
            default_memory_short_links(),
            Arc::new(ProKeyService::new_memory(must_new_pro_key_config())),
            normalize_env,
            watermark,
        )
    }

    pub(crate) fn new_with_services(
        short_links: Arc<ShortLinkService>,
        pro_keys: Arc<ProKeyService>,
        normalize_env: NormalizeEnv,
        watermark: WatermarkConfig,
    ) -> Self {
        Self {
            short_links,
            pro_keys,
            normalize_env,
            watermark,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_normalize_env(normalize_env: NormalizeEnv) -> Self {
        Self::new(normalize_env, WatermarkConfig::default())
    }

    #[cfg(test)]
    pub(crate) fn with_watermark(watermark: WatermarkConfig) -> Self {
        Self::new(NormalizeEnv::Runtime, watermark)
    }

    fn effective_watermark(&self, tier: &AuthTier) -> WatermarkConfig {
        WatermarkConfig {
            enabled: !tier.is_pro() && self.watermark.enabled,
            text: self.watermark.text.clone(),
        }
    }

    fn effective_watermark_with_custom(
        &self,
        tier: &AuthTier,
        custom_wm: Option<String>,
    ) -> WatermarkConfig {
        match custom_wm {
            Some(text) => WatermarkConfig {
                enabled: true,
                text,
            },
            None => self.effective_watermark(tier),
        }
    }

    fn resolve_output_and_short_link_id(
        &self,
        tier: &AuthTier,
        output: Option<McpOutputMode>,
        short_link_id: Option<String>,
    ) -> Result<(McpOutputMode, Option<String>), CallToolResult> {
        let clean_id = short_link_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        if let Some(id) = clean_id {
            if matches!(output, Some(McpOutputMode::Inline)) {
                return Err(CallToolResult::error(vec![ContentBlock::text(
                    "cannot combine output: \"inline\" with short_link_id",
                )]));
            }
            let valid_id = validate_fixed_short_link_id(tier, &id)
                .map_err(|err| CallToolResult::error(vec![ContentBlock::text(err.message)]))?;
            return Ok((McpOutputMode::ShortLink, Some(valid_id)));
        }
        Ok((output.unwrap_or_default(), None))
    }

    async fn persist_mcp_short_link(
        &self,
        req_ctx: &McpRequestContext,
        req: McpShortLinkRequest,
    ) -> Result<CreateShortLinkResponse, CallToolResult> {
        persist_short_link_core(PersistShortLinkCoreParams {
            short_links: &self.short_links,
            pro_keys: &self.pro_keys,
            watermark: &self.watermark,
            normalize_env: &self.normalize_env,
            origin: req_ctx.origin.as_deref(),
            tier: req_ctx.tier.clone(),
            short_link_id: req.short_link_id.as_deref(),
            value: req.value,
            format: req.format,
            scale: req.scale,
            limits: req.limits,
            repair_override: req.repair_override,
            ttl: req.ttl,
            expose_meta: None,
            signed_read: req.signed_read.unwrap_or(false),
            custom_watermark_text: req.custom_watermark_text,
        })
        .await
        .map_err(|err| CallToolResult::error(vec![ContentBlock::text(err.message)]))
    }

    async fn execute_markdown_report(
        &self,
        req_ctx: &McpRequestContext,
        params: RenderReportParams,
    ) -> Result<CallToolResult, ErrorData> {
        let RenderReportParams {
            markdown,
            title,
            theme,
            font_family,
            format,
            scale: scale_override,
            quality,
            repair: repair_override,
            output,
            ttl,
            signed_read,
            short_link_id,
            watermark_text,
            footer_text,
        } = params;
        let format: FormatType = format.unwrap_or(ImageFormat::Pdf).into();
        let (output, clean_short_link_id) =
            match self.resolve_output_and_short_link_id(&req_ctx.tier, output, short_link_id) {
                Ok(res) => res,
                Err(err_res) => return Ok(err_res),
            };
        let custom_wm = match validate_custom_brand_text(
            &self.watermark,
            &req_ctx.tier,
            watermark_text.as_deref(),
            "watermark_text",
        ) {
            Ok(wm) => wm,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        };
        let custom_footer = match validate_custom_brand_text(
            &self.watermark,
            &req_ctx.tier,
            footer_text.as_deref(),
            "footer_text",
        ) {
            Ok(ft) => ft,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        };
        let limits = render_limits_for_tier(&req_ctx.tier, self.pro_keys.config());
        if markdown.len() > limits.max_json_bytes {
            return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "Report payload ({} bytes) exceeds max_json_bytes ({})",
                markdown.len(),
                limits.max_json_bytes
            ))]));
        }
        let scale = match resolve_mcp_scale(format, scale_override, None) {
            Ok(s) => s,
            Err(err_res) => return Ok(err_res),
        };
        let quality = quality.unwrap_or(0).min(100);
        let alt_text = title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("report")
            .to_string();

        if matches!(output, McpOutputMode::ShortLink) {
            let mut obj = Map::new();
            obj.insert("type".to_string(), json!("markdown_report"));
            obj.insert("markdown".to_string(), Value::String(markdown));
            if let Some(t) = title
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                obj.insert("title".to_string(), Value::String(t));
            }
            if let Some(th) = theme
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                obj.insert("theme".to_string(), Value::String(th));
            }
            if let Some(ff) = font_family
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                obj.insert("font_family".to_string(), Value::String(ff));
            }
            if let Some(ft) = custom_footer {
                obj.insert("footer_text".to_string(), Value::String(ft));
            }
            if let Some(r) = repair_override {
                obj.insert("repair".to_string(), json!(r));
            }
            obj.insert("quality".to_string(), json!(quality));

            return match self
                .persist_mcp_short_link(
                    req_ctx,
                    McpShortLinkRequest {
                        short_link_id: clean_short_link_id,
                        value: Value::Object(obj),
                        format,
                        scale,
                        limits,
                        repair_override,
                        ttl,
                        signed_read,
                        custom_watermark_text: custom_wm,
                    },
                )
                .await
            {
                Ok(created) => Ok(short_link_tool_result(created, &alt_text, None)),
                Err(err_res) => Ok(err_res),
            };
        }

        let wm_text = if custom_wm.is_some() {
            custom_wm
        } else if !req_ctx.tier.is_pro() && self.watermark.enabled {
            let trimmed = self.watermark.text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            None
        };
        let norm_env = self.normalize_env.clone();
        let repair = repair_override.unwrap_or_else(|| norm_env.config().default_repair);
        let rendered = tokio::task::spawn_blocking(move || {
            report::render_markdown_report(
                &ReportRenderRequest {
                    markdown: &markdown,
                    title: title.as_deref(),
                    theme: theme.as_deref(),
                    font_family: font_family.as_deref(),
                    format,
                    quality,
                    scale,
                    repair,
                    watermark_text: wm_text.as_deref(),
                    footer_text: custom_footer.as_deref(),
                },
                &limits,
                &norm_env,
            )
        })
        .await
        .map_err(|err| {
            ErrorData::internal_error(format!("report render task failed: {err}"), None)
        })?;

        let rendered = match rendered {
            Ok(res) => res,
            Err(err) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
            }
        };
        Ok(CallToolResult::success(format_report_success_blocks(
            format,
            &rendered.bytes,
            rendered.page_count,
            rendered.applied_fixes,
            rendered.auto_font.as_deref(),
        )))
    }
}

#[tool_router]
impl ChartServer {
    #[tool(
        description = "List all 41 supported chart types (32 core charts + `multi` + 8 diagram languages: `mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`), 10 source-format transpilers, selection principle, 41-type selection & alternative guide, 8 disambiguation rules, self-correction loop, live themes, loaded fonts, registered GeoJSON maps, and RenderLimits.",
        annotations(
            title = "List chart types",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_chart_types(&self) -> Result<CallToolResult, ErrorData> {
        if self.normalize_env.is_scoped() {
            let payload = self.normalize_env.scope(build_list_chart_types_payload);
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
            return Ok(CallToolResult::success(vec![ContentBlock::text(text)]));
        }
        static CACHE: ListTypesCache = OnceLock::new();
        let epoch = cache::runtime_epoch();
        let lock = CACHE.get_or_init(|| RwLock::new(None));
        if let Some((cached_epoch, text)) = lock.read().as_ref()
            && *cached_epoch == epoch
        {
            return Ok(CallToolResult::success(vec![ContentBlock::text(
                text.clone(),
            )]));
        }
        let payload = build_list_chart_types_payload();
        let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
        *lock.write() = Some((epoch, text.clone()));
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(
        description = "Get the Draft 2020-12 JSON Schema (`essential` or `full`), runtime theme/dark_theme/font/map enums, per-type `selection_guide` / `disambiguation_rules`, and verified examples for any of the 41 chart types. Includes `diagram_capabilities` for diagram languages and all 26 canonical Mermaid examples (plus `diagram_type` filter) when `chart_type: \"mermaid\"`.",
        annotations(
            title = "Get chart schema",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn get_chart_schema(
        &self,
        Parameters(params): Parameters<GetChartSchemaParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if self.normalize_env.is_scoped() {
            return match self.normalize_env.scope(|| {
                build_enriched_schema(
                    params.chart_type,
                    params.level.into(),
                    params.diagram_type.as_deref(),
                )
            }) {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
                    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
                }
                Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
            };
        }
        static SCHEMA_CACHE: SchemaCache = OnceLock::new();
        let is_full = matches!(params.level, SchemaLevelParam::Full);
        let can_cache = params
            .diagram_type
            .as_deref()
            .is_none_or(|d| d.trim().is_empty());
        let epoch = cache::runtime_epoch();
        let lock = SCHEMA_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        if can_cache
            && let Some((cached_epoch, text)) = lock.read().get(&(params.chart_type, is_full))
            && *cached_epoch == epoch
        {
            return Ok(CallToolResult::success(vec![ContentBlock::text(
                text.clone(),
            )]));
        }
        match build_enriched_schema(
            params.chart_type,
            params.level.into(),
            params.diagram_type.as_deref(),
        ) {
            Ok(payload) => {
                let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
                if can_cache {
                    lock.write()
                        .insert((params.chart_type, is_full), (epoch, text.clone()));
                }
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
            }
            Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
        }
    }

    #[tool(
        description = "Validate chart JSON options against schema, RenderLimits, and diagram syntax without rendering. Returns up to 50 structured ValidationIssue objects (`code`, `path`, `expected`, `suggestion`, `line`) plus non-blocking CJK/font warnings.",
        annotations(
            title = "Validate chart options",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn validate_chart(
        &self,
        Parameters(params): Parameters<ValidateChartParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let chart_type = params.chart_type.as_str();
        let limits = must_new_render_limits();
        let mut value = Value::Object(params.options);
        if let Err(err) = extract_and_strip_scale(&mut value) {
            return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
        }
        let loaded = self.normalize_env.loaded_fonts();
        match self
            .normalize_env
            .scope(|| validate_with_warnings_with_fonts(chart_type, &value, &limits, &loaded))
        {
            Ok((issues, warnings)) => {
                let payload = json!({
                    "valid": issues.is_empty(),
                    "chart_type": chart_type,
                    "issue_count": issues.len(),
                    "issues": issues,
                    "warnings": warnings,
                });
                let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
            }
            Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
        }
    }

    #[tool(
        description = "Normalize (optional repair + CJK default font auto-selection), pre-validate, and render a chart from JSON options to an image (png, jpeg, webp), vector PDF (pdf embedded resource), SVG text, or a reachable `/s/{id}` short link (`output: \"short_link\"`). Raster formats default to `scale: 2` (range `1.0..=4.0`) and lossless RGBA PNG (`quality: 0`); vector `pdf` defaults to `scale: 1`. Defaults `allow_links` to `false` across all 8 diagram types and `repair` to `true`. Returns structured ValidationIssue errors if invalid, plus applied-fix metadata and non-blocking CJK/font warnings.",
        annotations(
            title = "Render chart",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn render_chart(
        &self,
        ext: rmcp::model::Extensions,
        Parameters(params): Parameters<RenderChartParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let req_ctx = extract_mcp_request_context(&ext);
        let chart_type = params.chart_type.as_str();
        let format: FormatType = params.format.into();
        let limits = render_limits_for_tier(&req_ctx.tier, self.pro_keys.config());
        let mut options = params.options;
        if is_diagram_chart_type(chart_type) && !options.contains_key("allow_links") {
            options.insert("allow_links".to_string(), Value::Bool(false));
        }
        let alt_text = options
            .get("title_text")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(chart_type)
            .to_string();
        let mut value = Value::Object(options);
        let body_scale = match extract_and_strip_scale(&mut value) {
            Ok(s) => s,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        };
        let opt_wm = match extract_and_strip_watermark_text(&mut value) {
            Ok(w) => w,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        };
        let (output, clean_short_link_id) = match self.resolve_output_and_short_link_id(
            &req_ctx.tier,
            params.output,
            params.short_link_id,
        ) {
            Ok(res) => res,
            Err(err_res) => return Ok(err_res),
        };
        let custom_wm = match validate_custom_brand_text(
            &self.watermark,
            &req_ctx.tier,
            params.watermark_text.as_deref().or(opt_wm.as_deref()),
            "watermark_text",
        ) {
            Ok(wm) => wm,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        };
        let effective_scale = params.scale.or(body_scale);

        if matches!(output, McpOutputMode::ShortLink) {
            let scale = match resolve_mcp_scale(format, params.scale, body_scale) {
                Ok(s) => s,
                Err(err_res) => return Ok(err_res),
            };
            if let Some(obj) = value.as_object_mut() {
                obj.insert("type".to_string(), Value::String(chart_type.to_string()));
            }
            return match self
                .persist_mcp_short_link(
                    &req_ctx,
                    McpShortLinkRequest {
                        short_link_id: clean_short_link_id,
                        value,
                        format,
                        scale,
                        limits,
                        repair_override: params.repair,
                        ttl: params.ttl,
                        signed_read: params.signed_read,
                        custom_watermark_text: custom_wm,
                    },
                )
                .await
            {
                Ok(created) => Ok(short_link_tool_result(created, &alt_text, None)),
                Err(err_res) => Ok(err_res),
            };
        }

        let report = match self.normalize_env.scope(|| {
            normalize_chart_value_env(
                chart_type,
                &mut value,
                &limits,
                params.repair,
                &self.normalize_env,
            )
        }) {
            Ok(report) => report,
            Err(err) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(
                    err.to_string(),
                )]));
            }
        };
        let loaded = self.normalize_env.loaded_fonts();
        render_validated_options_with_metadata(
            chart_type,
            value,
            McpRenderOptions {
                format,
                scale_override: effective_scale,
                limits,
                extra_warnings: Vec::new(),
                report,
                loaded_fonts: loaded,
                watermark: self.effective_watermark_with_custom(&req_ctx.tier, custom_wm),
                norm_env: self.normalize_env.clone(),
            },
        )
        .await
    }

    #[tool(
        description = "Validate diagram source text explicitly under a chosen diagram language (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`) against syntax rules and RenderLimits, returning line-numbered diagnostics, cross-language mismatch suggestions, non-fatal warnings, and CJK/font hints.",
        annotations(
            title = "Validate diagram source",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn validate_diagram(
        &self,
        Parameters(params): Parameters<ValidateDiagramParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let lang: charts_rs::DiagramLanguage = params.language.into();
        let limits = must_new_render_limits();
        let mut font_obj = Map::new();
        font_obj.insert("source".to_string(), Value::String(params.source.clone()));
        if let Some(font) = params.font_family {
            font_obj.insert("font_family".to_string(), Value::String(font));
        }
        let loaded = self.normalize_env.loaded_fonts();
        let font_warnings = collect_font_warnings_with_fonts(&Value::Object(font_obj), &loaded);

        let validation = self
            .normalize_env
            .scope(|| charts_rs::validate_diagram_with_limits(lang, &params.source, &limits));
        let issues: Vec<Value> = validation
            .issues
            .iter()
            .filter_map(|issue| serde_json::to_value(issue).ok())
            .collect();

        let payload = json!({
            "valid": validation.valid,
            "language": lang.as_str(),
            "issue_count": issues.len(),
            "issues": issues,
            "warnings": font_warnings,
        });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(
        description = "Normalize (optional repair + CJK default font auto-selection) and render diagram source text explicitly as one of the 8 pure-Rust diagram languages (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`) to an image (png, jpeg, webp), vector PDF (pdf embedded resource), SVG text, or a reachable `/s/{id}` short link (`output: \"short_link\"`). Raster formats default to `scale: 2` (range `1.0..=4.0`), vector `pdf` defaults to `scale: 1`, `allow_links` defaults to `false`, and `repair` defaults to `true`.",
        annotations(
            title = "Render diagram",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn render_diagram(
        &self,
        ext: rmcp::model::Extensions,
        Parameters(params): Parameters<RenderDiagramParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let req_ctx = extract_mcp_request_context(&ext);
        let lang: charts_rs::DiagramLanguage = params.language.into();
        let format: FormatType = params.format.into();
        let (output, clean_short_link_id) = match self.resolve_output_and_short_link_id(
            &req_ctx.tier,
            params.output,
            params.short_link_id,
        ) {
            Ok(res) => res,
            Err(err_res) => return Ok(err_res),
        };
        let custom_wm = match validate_custom_brand_text(
            &self.watermark,
            &req_ctx.tier,
            params.watermark_text.as_deref(),
            "watermark_text",
        ) {
            Ok(wm) => wm,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        };
        let limits = render_limits_for_tier(&req_ctx.tier, self.pro_keys.config());

        let mut options = Map::new();
        options.insert(
            "allow_links".to_string(),
            Value::Bool(params.allow_links.unwrap_or(false)),
        );
        if let Some(theme) = params.theme.and_then(ThemeParam::into_non_empty_value) {
            options.insert("theme".to_string(), theme);
        }
        if let Some(dark_theme) = params.dark_theme.and_then(ThemeParam::into_non_empty_value) {
            options.insert("dark_theme".to_string(), dark_theme);
        }
        if let Some(font) = params.font_family.filter(|s| !s.trim().is_empty()) {
            options.insert("font_family".to_string(), Value::String(font));
        }
        if let Some(width) = params.width {
            options.insert("width".to_string(), json!(width));
        }
        if let Some(height) = params.height {
            options.insert("height".to_string(), json!(height));
        }
        let alt_text = params
            .title_text
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| lang.as_str())
            .to_string();
        if let Some(title) = params.title_text {
            options.insert("title_text".to_string(), Value::String(title));
        }
        if let Some(compact) = params.compact {
            options.insert("compact".to_string(), Value::Bool(compact));
        }
        if let Some(sketch) = params.sketch {
            options.insert("sketch".to_string(), Value::Bool(sketch));
        }
        if let Some(text_as_paths) = params.text_as_paths {
            options.insert("text_as_paths".to_string(), Value::Bool(text_as_paths));
        }
        if let Some(animation) = params.animation {
            options.insert("animation".to_string(), Value::Bool(animation));
        }

        let (repaired_source, report, mut issues) = self.normalize_env.scope(|| {
            normalize_diagram_input_env(
                lang,
                &params.source,
                &mut options,
                &limits,
                params.repair,
                &self.normalize_env,
            )
        });

        let has_error = issues
            .iter()
            .any(|issue| issue.severity == charts_rs::DiagramSeverity::Error);
        if has_error {
            let mut font_obj = options;
            font_obj.insert("source".to_string(), Value::String(repaired_source));
            let loaded = self.normalize_env.loaded_fonts();
            let mut payload = json!({
                "valid": false,
                "language": lang.as_str(),
                "issue_count": issues.len(),
                "issues": issues,
                "warnings": collect_font_warnings_with_fonts(&Value::Object(font_obj), &loaded),
            });
            if !report.applied_fixes.is_empty()
                && let Some(obj) = payload.as_object_mut()
            {
                obj.insert("applied_fixes".to_string(), json!(report.applied_fixes));
            }
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            )]));
        }

        let extra_warnings: Vec<String> = issues
            .drain(..)
            .filter(|issue| issue.severity == charts_rs::DiagramSeverity::Warning)
            .map(|issue| match issue.line {
                Some(line) => format!("line {line}: {}", issue.message),
                None => issue.message,
            })
            .collect();

        options.insert("source".to_string(), Value::String(repaired_source));
        if matches!(output, McpOutputMode::ShortLink) {
            let scale = match resolve_mcp_scale(format, params.scale, None) {
                Ok(s) => s,
                Err(err_res) => return Ok(err_res),
            };
            options.insert("type".to_string(), Value::String(lang.as_str().to_string()));
            let diagram_fixes = report.applied_fix_count();
            return match self
                .persist_mcp_short_link(
                    &req_ctx,
                    McpShortLinkRequest {
                        short_link_id: clean_short_link_id,
                        value: Value::Object(options),
                        format,
                        scale,
                        limits,
                        repair_override: params.repair,
                        ttl: params.ttl,
                        signed_read: params.signed_read,
                        custom_watermark_text: custom_wm,
                    },
                )
                .await
            {
                Ok(created) => Ok(short_link_tool_result(
                    created,
                    &alt_text,
                    Some(diagram_fixes),
                )),
                Err(err_res) => Ok(err_res),
            };
        }

        let loaded = self.normalize_env.loaded_fonts();
        render_validated_options_with_metadata(
            lang.as_str(),
            Value::Object(options),
            McpRenderOptions {
                format,
                scale_override: params.scale,
                limits,
                extra_warnings,
                report,
                loaded_fonts: loaded,
                watermark: self.effective_watermark_with_custom(&req_ctx.tier, custom_wm),
                norm_env: self.normalize_env.clone(),
            },
        )
        .await
    }

    #[tool(
        description = "Deterministically render a multi-chart Markdown report (supporting `#`..`###` headings, lists, GFM tables, `---` page breaks, and fenced chart/diagram blocks) into multi-page A4 vector PDF (default), continuous tall PNG/SVG card, JPEG, WebP, or a reachable `/s/{id}` short link (`output: \"short_link\"`).",
        annotations(
            title = "Render Markdown report",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn render_report(
        &self,
        ext: rmcp::model::Extensions,
        Parameters(params): Parameters<RenderReportParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let req_ctx = extract_mcp_request_context(&ext);
        self.execute_markdown_report(&req_ctx, params).await
    }

    #[tool(
        description = "Type-safely bind a `data` JSON object into either a named `preset` (`weekly_kpi`, `daily_inspection`, `sql_insight`, `billing_statement`, `weekly_report`) or an inline `template` (Chart JSON or Markdown), rendering PDF/PNG/SVG/JPEG/WebP inline or persisting a `/s/{id}` short link (`output: \"short_link\"`).",
        annotations(
            title = "Render template or preset",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn render_template(
        &self,
        ext: rmcp::model::Extensions,
        Parameters(params): Parameters<RenderTemplateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let req_ctx = extract_mcp_request_context(&ext);
        let limits = render_limits_for_tier(&req_ctx.tier, self.pro_keys.config());
        let preset_name = params
            .preset
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let spec = match (preset_name, params.template) {
            (Some(name), None) => match template::presets::get_preset(name) {
                Some(entry) => entry.template,
                None => {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                        "preset `{name}` not found"
                    ))]));
                }
            },
            (None, Some(tpl_val)) => match tpl_val {
                Value::Object(_) => TemplateSpec::ChartJson(tpl_val),
                Value::String(s) => TemplateSpec::Markdown(s),
                _ => {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        "`template` must be a Chart JSON object or Markdown string",
                    )]));
                }
            },
            _ => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(
                    "exactly one of `preset` or `template` must be provided",
                )]));
            }
        };

        match spec {
            TemplateSpec::Markdown(md_tpl) => {
                let bound_md = match template::bind_markdown_template(&md_tpl, &params.data) {
                    Ok(md) => md,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                    }
                };
                self.execute_markdown_report(
                    &req_ctx,
                    RenderReportParams {
                        markdown: bound_md,
                        title: None,
                        theme: None,
                        font_family: None,
                        format: params.format.or(Some(ImageFormat::Pdf)),
                        scale: params.scale,
                        quality: params.quality,
                        repair: params.repair,
                        output: params.output,
                        ttl: params.ttl,
                        signed_read: params.signed_read,
                        short_link_id: params.short_link_id,
                        watermark_text: params.watermark_text,
                        footer_text: params.footer_text,
                    },
                )
                .await
            }
            TemplateSpec::ChartJson(tpl) => {
                let (output, clean_short_link_id) = match self.resolve_output_and_short_link_id(
                    &req_ctx.tier,
                    params.output,
                    params.short_link_id,
                ) {
                    Ok(res) => res,
                    Err(err_res) => return Ok(err_res),
                };
                let custom_wm = match validate_custom_brand_text(
                    &self.watermark,
                    &req_ctx.tier,
                    params.watermark_text.as_deref(),
                    "watermark_text",
                ) {
                    Ok(wm) => wm,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                    }
                };
                let custom_footer = match validate_custom_brand_text(
                    &self.watermark,
                    &req_ctx.tier,
                    params.footer_text.as_deref(),
                    "footer_text",
                ) {
                    Ok(ft) => ft,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                    }
                };
                if custom_footer.is_some() {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        "`footer_text` is only supported for Markdown report templates; use `watermark_text` for charts",
                    )]));
                }

                let mut bound = match template::bind_chart_template(&tpl, &params.data) {
                    Ok(val) => val,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                    }
                };
                let format: FormatType = params.format.unwrap_or(ImageFormat::Png).into();
                let body_scale = match extract_and_strip_scale(&mut bound) {
                    Ok(s) => s,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                    }
                };
                let tpl_wm = match extract_and_strip_watermark_text(&mut bound) {
                    Ok(w) => w,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                    }
                };
                let custom_wm = if custom_wm.is_some() {
                    custom_wm
                } else {
                    match validate_custom_brand_text(
                        &self.watermark,
                        &req_ctx.tier,
                        tpl_wm.as_deref(),
                        "watermark_text",
                    ) {
                        Ok(wm) => wm,
                        Err(err) => {
                            return Ok(CallToolResult::error(vec![ContentBlock::text(
                                err.message,
                            )]));
                        }
                    }
                };
                let scale = match resolve_mcp_scale(format, params.scale, body_scale) {
                    Ok(s) => s,
                    Err(err_res) => return Ok(err_res),
                };
                if let Some(q) = params.quality
                    && let Some(obj) = bound.as_object_mut()
                {
                    obj.insert("quality".to_string(), json!(q.min(100)));
                }
                let bound_bytes = serde_json::to_vec(&bound).unwrap_or_default();
                if let Err(err) =
                    validate_render_input_with_limits(&bound_bytes, Some(scale), &limits)
                {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)]));
                }

                let chart_type_raw = bound
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let chart_type = normalize_chart_type(&chart_type_raw).to_string();
                let alt_text = bound
                    .get("title_text")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(if chart_type.is_empty() {
                        "chart"
                    } else {
                        chart_type.as_str()
                    })
                    .to_string();

                if matches!(output, McpOutputMode::ShortLink) {
                    return match self
                        .persist_mcp_short_link(
                            &req_ctx,
                            McpShortLinkRequest {
                                short_link_id: clean_short_link_id,
                                value: bound,
                                format,
                                scale,
                                limits,
                                repair_override: params.repair,
                                ttl: params.ttl,
                                signed_read: params.signed_read,
                                custom_watermark_text: custom_wm,
                            },
                        )
                        .await
                    {
                        Ok(created) => Ok(short_link_tool_result(created, &alt_text, None)),
                        Err(err_res) => Ok(err_res),
                    };
                }

                if chart_type.is_empty() {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        "bound template JSON must include non-empty `type`",
                    )]));
                }
                let report = match self.normalize_env.scope(|| {
                    normalize_chart_value_env(
                        &chart_type,
                        &mut bound,
                        &limits,
                        params.repair,
                        &self.normalize_env,
                    )
                }) {
                    Ok(report) => report,
                    Err(err) => {
                        return Ok(CallToolResult::error(vec![ContentBlock::text(
                            err.to_string(),
                        )]));
                    }
                };
                let loaded = self.normalize_env.loaded_fonts();
                render_validated_options_with_metadata(
                    &chart_type,
                    bound,
                    McpRenderOptions {
                        format,
                        scale_override: Some(scale),
                        limits,
                        extra_warnings: Vec::new(),
                        report,
                        loaded_fonts: loaded,
                        watermark: self.effective_watermark_with_custom(&req_ctx.tier, custom_wm),
                        norm_env: self.normalize_env.clone(),
                    },
                )
                .await
            }
        }
    }

    #[tool(
        description = "Deterministically transpile 10 structured engineering formats (`sql_ddl`, `markdown_outline`, `json`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `cargo_metadata`, `go_mod_graph`, `package_lock`) into Mermaid or Graphviz DOT source text, optionally rendering to PNG/JPEG/WebP/PDF/SVG (`render: true`, with optional `compact` and `sketch`).",
        annotations(
            title = "Convert structured source to diagram",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn convert_source(
        &self,
        ext: rmcp::model::Extensions,
        Parameters(params): Parameters<ConvertSourceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let req_ctx = extract_mcp_request_context(&ext);
        let fmt: charts_rs::SourceFormat = params.source_format.into();
        let limits = render_limits_for_tier(&req_ctx.tier, self.pro_keys.config());
        if params.input.len() > limits.max_json_bytes {
            return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "Input payload ({} bytes) exceeds max_json_bytes ({})",
                params.input.len(),
                limits.max_json_bytes
            ))]));
        }

        let input = params.input;
        let limits_for_convert = limits.clone();
        let norm_env_for_convert = self.normalize_env.clone();
        let converted = tokio::task::spawn_blocking(move || {
            norm_env_for_convert
                .scope(|| charts_rs::convert_source_with_limits(fmt, &input, &limits_for_convert))
        })
        .await
        .map_err(|err| ErrorData::internal_error(format!("convert task failed: {err}"), None))?;

        let converted = match converted {
            Ok(res) => res,
            Err(err) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(
                    err.to_string(),
                )]));
            }
        };

        let meta_text = serde_json::to_string_pretty(&json!({
            "source_format": fmt.as_str(),
            "language": converted.language.as_str(),
            "source": converted.source,
        }))
        .unwrap_or_default();

        if !params.render.unwrap_or(false) {
            return Ok(CallToolResult::success(vec![ContentBlock::text(meta_text)]));
        }

        let format: FormatType = params.format.into();
        let mut options = Map::new();
        options.insert("source".to_string(), Value::String(converted.source));
        options.insert("allow_links".to_string(), Value::Bool(false));
        if let Some(theme) = params.theme.and_then(ThemeParam::into_non_empty_value) {
            options.insert("theme".to_string(), theme);
        }
        if let Some(font) = params.font_family.filter(|s| !s.trim().is_empty()) {
            options.insert("font_family".to_string(), Value::String(font));
        }
        if let Some(title) = params.title_text {
            options.insert("title_text".to_string(), Value::String(title));
        }
        if let Some(compact) = params.compact {
            options.insert("compact".to_string(), Value::Bool(compact));
        }
        if let Some(sketch) = params.sketch {
            options.insert("sketch".to_string(), Value::Bool(sketch));
        }

        let mut value = Value::Object(options);
        let report = match self.normalize_env.scope(|| {
            normalize_chart_value_env(
                converted.language.as_str(),
                &mut value,
                &limits,
                params.repair,
                &self.normalize_env,
            )
        }) {
            Ok(report) => report,
            Err(err) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(
                    err.to_string(),
                )]));
            }
        };
        let loaded = self.normalize_env.loaded_fonts();
        let mut res = render_validated_options_with_metadata(
            converted.language.as_str(),
            value,
            McpRenderOptions {
                format,
                scale_override: params.scale,
                limits,
                extra_warnings: Vec::new(),
                report,
                loaded_fonts: loaded,
                watermark: self.effective_watermark(&req_ctx.tier),
                norm_env: self.normalize_env.clone(),
            },
        )
        .await?;
        if !res.is_error.unwrap_or(false) {
            res.content.push(ContentBlock::text(meta_text));
        }
        Ok(res)
    }
}

#[tool_handler(name = "charts-rs-web")]
impl ServerHandler for ChartServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(
            "charts-rs-web",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(server_instructions())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(static_resources()))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(
            static_resource_templates(),
        ))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let uri = request.uri;
        let uri_for_blocking = uri.clone();
        let norm_env = self.normalize_env.clone();
        let (text, mime) = tokio::task::spawn_blocking(move || {
            if norm_env.is_scoped() {
                norm_env.scope(|| read_resource_content_uncached(uri_for_blocking.as_str()))
            } else {
                read_resource_content(uri_for_blocking.as_str())
            }
        })
        .await
        .map_err(|err| ErrorData::internal_error(format!("read resource failed: {err}"), None))??;
        Ok(
            ReadResourceResult::new(vec![ResourceContents::text(text, uri).with_mime_type(mime)])
                .into(),
        )
    }
}

/// 创建MCP服务(Streamable HTTP)，无状态且以json响应
#[allow(dead_code)]
pub fn new_service() -> StreamableHttpService<ChartServer, NeverSessionManager> {
    new_service_with_watermark(must_new_watermark_config())
}

/// 创建带指定水印配置的 MCP 服务
pub fn new_service_with_watermark(
    watermark: WatermarkConfig,
) -> StreamableHttpService<ChartServer, NeverSessionManager> {
    let mcp_config = must_new_mcp_config();
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(mcp_config.allowed_hosts);
    StreamableHttpService::new(
        move || Ok(ChartServer::new(NormalizeEnv::Runtime, watermark.clone())),
        Arc::new(NeverSessionManager::default()),
        config,
    )
}

async fn mcp_auth_and_rate_limit(
    State(state): State<McpHttpState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let tier = match extract_pro_key_from_request(req.headers(), req.uri()) {
        None => AuthTier::Free,
        Some(raw_key) => match state.pro_keys.authenticate(&raw_key).await {
            Ok(tier) => tier,
            Err(err) => return HttpError::from(err).into_response(),
        },
    };

    let (bucket_key, rpm) = match &tier {
        AuthTier::Pro { key_id } => (format!("key:{key_id}"), state.pro_keys.config().pro_rpm),
        AuthTier::Free => {
            let ip = extract_client_ip(req.headers(), req.extensions());
            (format!("ip:{ip}"), state.pro_keys.config().free_rpm)
        }
    };

    if let RateLimitDecision::Limited { retry_after_secs } =
        state.rate_limiter.check_and_take(&bucket_key, rpm)
    {
        return rate_limited_response(retry_after_secs);
    }

    let origin = resolve_request_origin(req.headers());
    req.extensions_mut()
        .insert(McpRequestContext { tier, origin });
    next.run(req).await
}

/// 创建带 Pro Key 鉴权、限流与短链持久化能力的 MCP Axum Router
pub fn new_mcp_router_with_services_and_watermark(
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    watermark: WatermarkConfig,
) -> Router {
    new_mcp_router_with_all(short_links, pro_keys, NormalizeEnv::Runtime, watermark)
}

pub(crate) fn new_mcp_router_with_all(
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    normalize_env: NormalizeEnv,
    watermark: WatermarkConfig,
) -> Router {
    let mcp_config = must_new_mcp_config();
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(mcp_config.allowed_hosts);
    let sl = short_links;
    let pk = pro_keys.clone();
    let norm = normalize_env;
    let wm = watermark;
    let service = StreamableHttpService::new(
        move || {
            Ok(ChartServer::new_with_services(
                sl.clone(),
                pk.clone(),
                norm.clone(),
                wm.clone(),
            ))
        },
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let state = McpHttpState {
        pro_keys,
        rate_limiter: Arc::new(RateLimiter::default()),
    };
    Router::new()
        .fallback_service(service)
        .layer(from_fn_with_state(state, mcp_auth_and_rate_limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_type_enum_matches_charts_rs_catalog() {
        let mut expected: Vec<&'static str> = charts_rs::list_chart_types().to_vec();
        expected.sort_unstable();

        let all_variants = [
            ChartType::Bar,
            ChartType::BoxPlot,
            ChartType::Bullet,
            ChartType::C4,
            ChartType::Calendar,
            ChartType::Candlestick,
            ChartType::Chord,
            ChartType::D2,
            ChartType::Dbml,
            ChartType::Dot,
            ChartType::Funnel,
            ChartType::Gantt,
            ChartType::Gauge,
            ChartType::Graph,
            ChartType::Heatmap,
            ChartType::Histogram,
            ChartType::HorizontalBar,
            ChartType::Line,
            ChartType::Lines,
            ChartType::Map,
            ChartType::Mermaid,
            ChartType::Multi,
            ChartType::Parallel,
            ChartType::Pie,
            ChartType::Plantuml,
            ChartType::PolarBar,
            ChartType::Radar,
            ChartType::Sankey,
            ChartType::Scatter,
            ChartType::Stat,
            ChartType::Sunburst,
            ChartType::Svgbob,
            ChartType::Table,
            ChartType::ThemeRiver,
            ChartType::Timeline,
            ChartType::Tree,
            ChartType::Treemap,
            ChartType::Venn,
            ChartType::Waterfall,
            ChartType::Wavedrom,
            ChartType::WordCloud,
        ];
        let mut actual: Vec<&'static str> = all_variants.iter().map(|t| t.as_str()).collect();
        actual.sort_unstable();
        assert_eq!(actual, expected);

        for t in all_variants {
            let parsed: ChartType =
                serde_json::from_value(Value::String(t.as_str().to_string())).unwrap();
            assert_eq!(parsed, t);
        }
        for (alias, expected_variant) in [
            ("multi_chart", ChartType::Multi),
            ("guage", ChartType::Gauge),
            ("graphviz", ChartType::Dot),
            ("puml", ChartType::Plantuml),
            ("plant_uml", ChartType::Plantuml),
            ("structurizr", ChartType::C4),
            ("bob", ChartType::Svgbob),
            ("wave_drom", ChartType::Wavedrom),
        ] {
            assert_eq!(
                serde_json::from_value::<ChartType>(Value::String(alias.into())).unwrap(),
                expected_variant
            );
        }
    }

    #[test]
    fn selection_guide_covers_all_chart_types_and_valid_disambiguation_rules() {
        let mut expected: Vec<&'static str> = charts_rs::list_chart_types().to_vec();
        expected.sort_unstable();

        let mut actual: Vec<&'static str> = CHART_SELECTION_GUIDE
            .iter()
            .map(|entry| entry.chart_type)
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected);

        let core_count = CHART_SELECTION_GUIDE
            .iter()
            .filter(|entry| entry.category == "core")
            .count();
        let diagram_count = CHART_SELECTION_GUIDE
            .iter()
            .filter(|entry| entry.category == "diagram")
            .count();
        assert_eq!(core_count, 33);
        assert_eq!(diagram_count, 8);

        for entry in CHART_SELECTION_GUIDE {
            assert!(!entry.best_used_for.is_empty());
            assert!(!entry.prefer_alternatives_when.is_empty());
            assert!(!entry.primary_data_keys.is_empty());
        }

        assert_eq!(DISAMBIGUATION_RULES.len(), 8);
        for rule in DISAMBIGUATION_RULES {
            assert!(!rule.topic.is_empty());
            assert!(!rule.rule.is_empty());
            assert!(!rule.chart_types.is_empty());
            for ty in rule.chart_types {
                assert!(
                    expected.contains(ty),
                    "unknown chart type `{ty}` in disambiguation rule `{}`",
                    rule.topic
                );
            }
        }
    }

    #[tokio::test]
    async fn validate_and_render_diagram_enforce_source_and_node_limits() {
        let server = ChartServer::default();
        let limits = must_new_render_limits();

        let mut oversized_src = String::from("flowchart LR\n");
        while oversized_src.len() <= limits.max_mermaid_source {
            oversized_src.push_str("  A --> B\n");
        }
        let val_oversized = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: oversized_src.clone(),
                font_family: None,
            }))
            .await
            .unwrap();
        let val_json: Value =
            serde_json::from_str(val_oversized.content[0].as_text().unwrap().text.as_str())
                .unwrap();
        assert_eq!(val_json["valid"], false);
        assert_eq!(val_json["issues"][0]["code"], "limit_exceeded");

        let ren_oversized = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: oversized_src,
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(ren_oversized.is_error, Some(true));
        let ren_json: Value =
            serde_json::from_str(ren_oversized.content[0].as_text().unwrap().text.as_str())
                .unwrap();
        assert_eq!(ren_json["issues"][0]["code"], "limit_exceeded");

        let mut too_many_nodes = String::from("flowchart LR\n");
        for i in 0..=(limits.max_nodes / 2) {
            too_many_nodes.push_str(&format!("  a{i}-->b{i}\n"));
        }
        assert!(too_many_nodes.len() < limits.max_mermaid_source);
        let val_nodes = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: too_many_nodes.clone(),
                font_family: None,
            }))
            .await
            .unwrap();
        let nodes_json: Value =
            serde_json::from_str(val_nodes.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(nodes_json["valid"], false);
        assert!(
            nodes_json["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "limit_exceeded" && i["feature"] == "limit.max_nodes"),
            "expected limit.max_nodes issue, got {nodes_json}"
        );

        let ren_nodes = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: too_many_nodes,
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(ren_nodes.is_error, Some(true));
        let ren_nodes_json: Value =
            serde_json::from_str(ren_nodes.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert!(
            ren_nodes_json["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "limit_exceeded" && i["feature"] == "limit.max_nodes"),
            "expected limit.max_nodes error in render_diagram, got {ren_nodes_json}"
        );
    }

    #[test]
    fn list_chart_types_and_schemas_provide_complete_context() {
        let catalog_payload = build_list_chart_types_payload();
        assert_eq!(
            catalog_payload["chart_types"].as_array().unwrap().len(),
            charts_rs::list_chart_types().len()
        );
        assert_eq!(
            catalog_payload["diagram_languages"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
        assert_eq!(
            catalog_payload["source_formats"].as_array().unwrap().len(),
            10
        );
        assert!(
            catalog_payload["selection_principle"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(catalog_payload["common_enhancements"].is_string());
        assert!(catalog_payload["self_correction_loop"].is_string());
        assert_eq!(
            catalog_payload["selection_and_variant_guide"]
                .as_array()
                .unwrap()
                .len(),
            41
        );
        assert_eq!(
            catalog_payload["disambiguation_rules"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
        assert!(
            catalog_payload["runtime"]["themes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "grafana")
        );
        assert!(
            catalog_payload["runtime"]["maps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["name"] == "demo")
        );
        assert!(
            catalog_payload["runtime"]["limits"]["max_diagram_source"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert!(
            catalog_payload["runtime"]["limits"]["max_nodes"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert!(
            catalog_payload["runtime"]["limits"]["max_svg_bytes"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(
            catalog_payload["runtime"]["dot"]["allow_links_default"],
            false
        );

        for new_type in [
            ChartType::Dot,
            ChartType::C4,
            ChartType::D2,
            ChartType::Dbml,
            ChartType::Plantuml,
            ChartType::Wavedrom,
            ChartType::Svgbob,
            ChartType::Stat,
            ChartType::Timeline,
            ChartType::Venn,
            ChartType::WordCloud,
        ] {
            let schema = build_enriched_schema(new_type, SchemaLevel::Essential, None).unwrap();
            assert!(
                !schema["examples"].as_array().unwrap().is_empty(),
                "missing examples for {:?}",
                new_type
            );
            assert_eq!(schema["selection_guide"]["chart_type"], new_type.as_str());
            if is_diagram_chart_type(new_type.as_str()) {
                assert!(schema["diagram_capabilities"].is_object());
            }
        }
        let gauge_full = build_enriched_schema(ChartType::Gauge, SchemaLevel::Full, None).unwrap();
        assert_eq!(gauge_full["selection_guide"]["chart_type"], "gauge");
        assert!(
            gauge_full["disambiguation_rules"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["topic"] == "KPIs")
        );
        assert!(gauge_full["schema"]["properties"]["value_precision"].is_object());

        let dot_schema =
            build_enriched_schema(ChartType::Dot, SchemaLevel::Essential, None).unwrap();
        assert_eq!(dot_schema["dot_capabilities"]["allow_links_default"], false);

        let bar_essential =
            build_enriched_schema(ChartType::Bar, SchemaLevel::Essential, None).unwrap();
        let bar_full = build_enriched_schema(ChartType::Bar, SchemaLevel::Full, None).unwrap();
        assert!(bar_essential["schema"].to_string().len() < bar_full["schema"].to_string().len());
        assert!(bar_essential["schema"]["properties"]["theme"]["oneOf"][0]["enum"].is_array());
        assert!(bar_essential["schema"]["properties"]["theme"]["enum"].is_null());
        assert!(
            bar_full["schema"]["properties"]["theme"]["oneOf"][1]["properties"]["extends"]["enum"]
                .is_array()
        );
        assert!(bar_full["schema"]["properties"]["dark_theme"]["oneOf"][0]["enum"].is_array());
        assert!(bar_full["schema"]["properties"]["dark_theme"]["oneOf"][1]["properties"]["extends"]["enum"].is_array());
        assert!(bar_essential["schema"]["properties"]["font_family"]["enum"].is_array());
        assert!(bar_full["schema"]["properties"]["font_family"]["enum"].is_array());
        assert!(!bar_essential["examples"].as_array().unwrap().is_empty());

        let map_schema =
            build_enriched_schema(ChartType::Map, SchemaLevel::Essential, None).unwrap();
        let maps_arr = map_schema["registered_maps"].as_array().unwrap();
        let demo = maps_arr.iter().find(|m| m["name"] == "demo").unwrap();
        assert!(!demo["regions"].as_array().unwrap().is_empty());

        let mermaid_all =
            build_enriched_schema(ChartType::Mermaid, SchemaLevel::Essential, None).unwrap();
        let mermaid_rules = mermaid_all["disambiguation_rules"].as_array().unwrap();
        assert!(
            mermaid_rules
                .iter()
                .any(|r| r["topic"] == "Core JSON charts vs mermaid chart adapters")
        );
        assert!(mermaid_rules.iter().any(|r| r["topic"] == "Diagrams"));
        assert_eq!(
            mermaid_all["examples"].as_array().unwrap().len(),
            examples::all_mermaid_examples().len()
        );
        assert!(mermaid_all["mermaid_capabilities"]["supported_diagrams"].is_array());
        assert!(mermaid_all["mermaid_capabilities"]["unsupported_diagrams"].is_array());
        assert_eq!(
            mermaid_all["mermaid_capabilities"]["allow_links_default"],
            false
        );
        let features = mermaid_all["mermaid_capabilities"]["features"]
            .as_array()
            .unwrap();
        assert!(
            features
                .iter()
                .any(|f| f.as_str().unwrap_or_default().contains("orthogonal"))
        );

        let mermaid_flow = build_enriched_schema(
            ChartType::Mermaid,
            SchemaLevel::Essential,
            Some("flowchart"),
        )
        .unwrap();
        assert!(mermaid_flow["examples"].as_array().unwrap().len() >= 2);

        let mermaid_seq = build_enriched_schema(
            ChartType::Mermaid,
            SchemaLevel::Essential,
            Some("sequenceDiagram"),
        )
        .unwrap();
        assert_eq!(mermaid_seq["examples"].as_array().unwrap().len(), 1);
        assert_eq!(
            mermaid_seq["examples"][0]["diagram_type"],
            "sequenceDiagram"
        );

        let mermaid_c4 = build_enriched_schema(
            ChartType::Mermaid,
            SchemaLevel::Essential,
            Some("C4Container"),
        )
        .unwrap();
        assert_eq!(mermaid_c4["examples"].as_array().unwrap().len(), 1);
        assert_eq!(mermaid_c4["examples"][0]["diagram_type"], "C4Container");

        let mermaid_git =
            build_enriched_schema(ChartType::Mermaid, SchemaLevel::Essential, Some("gitGraph"))
                .unwrap();
        assert_eq!(mermaid_git["examples"].as_array().unwrap().len(), 1);
        assert_eq!(mermaid_git["examples"][0]["diagram_type"], "gitGraph");

        let mermaid_packet =
            build_enriched_schema(ChartType::Mermaid, SchemaLevel::Essential, Some("packet"))
                .unwrap();
        assert_eq!(mermaid_packet["requested_diagram_type"], "packet-beta");
        assert_eq!(mermaid_packet["examples"][0]["diagram_type"], "packet-beta");

        let mermaid_journey =
            build_enriched_schema(ChartType::Mermaid, SchemaLevel::Essential, Some("journey"))
                .unwrap();
        assert_eq!(mermaid_journey["examples"].as_array().unwrap().len(), 1);
        assert_eq!(mermaid_journey["examples"][0]["diagram_type"], "journey");

        let mermaid_req = build_enriched_schema(
            ChartType::Mermaid,
            SchemaLevel::Essential,
            Some("requirementDiagram"),
        )
        .unwrap();
        assert_eq!(mermaid_req["examples"].as_array().unwrap().len(), 1);
        assert_eq!(
            mermaid_req["examples"][0]["diagram_type"],
            "requirementDiagram"
        );
    }

    #[test]
    fn cjk_and_unknown_font_warnings_behave_as_expected() {
        let missing_font = json!({
            "font_family": "DoesNotExistFont",
            "x_axis_data": ["Mon"],
            "series_list": [{"name": "A", "data": [1]}]
        });
        let warnings = collect_font_warnings(&missing_font);
        assert!(warnings.iter().any(|w| w.contains("DoesNotExistFont")));

        let cjk_default = json!({
            "title_text": "月度访问量",
            "x_axis_data": ["周一", "周二"],
            "series_list": [{"name": "访问", "data": [10, 20]}]
        });
        let cjk_warnings = collect_font_warnings(&cjk_default);
        assert!(cjk_warnings.iter().any(|w| w.contains("CJK")));
    }

    #[tokio::test]
    async fn mcp_tools_validate_render_and_mermaid_allow_links() {
        let server = ChartServer::default();
        let info = server.get_info();
        assert!(info.capabilities.tools.is_some());
        assert!(info.capabilities.resources.is_some());

        // Multi-issue validation returns all errors in one pass
        let bad_opts = serde_json::from_str::<Map<String, Value>>(
            r#"{"theme":"bad_theme","x_axis_data":["A"],"series_list":[{"name":"S","lable_show":true,"data":[1]}]}"#,
        )
        .unwrap();
        let val_res = server
            .validate_chart(Parameters(ValidateChartParams {
                chart_type: ChartType::Bar,
                options: bad_opts.clone(),
            }))
            .await
            .unwrap();
        let val_text = val_res.content[0].as_text().unwrap().text.as_str();
        let val_json: Value = serde_json::from_str(val_text).unwrap();
        assert_eq!(val_json["valid"], false);
        assert!(val_json["issue_count"].as_u64().unwrap() >= 2);

        // render_chart repairs typo `lable_show` by default (leaving 1 issue: bad_theme),
        // while explicit repair=false preserves both issues strictly.
        let err_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bad_opts.clone(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(err_res.is_error, Some(true));
        let err_json: Value =
            serde_json::from_str(err_res.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(err_json["issues"].as_array().unwrap().len(), 1);
        assert_eq!(err_json["issues"][0]["code"], "unknown_theme");

        let strict_err_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bad_opts,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: Some(false),
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(strict_err_res.is_error, Some(true));
        let strict_err_json: Value =
            serde_json::from_str(strict_err_res.content[0].as_text().unwrap().text.as_str())
                .unwrap();
        assert!(strict_err_json["issues"].as_array().unwrap().len() >= 2);

        // render_chart defaults PNG raster scale to 2x and supports explicit scale=1
        let bar_opts = serde_json::from_str::<Map<String, Value>>(
            r#"{"width":80,"height":48,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[1,3]}]}"#,
        )
        .unwrap();
        let png_2x_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts.clone(),
                    format: ImageFormat::Png,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(png_2x_res.is_error, Some(true));
        let png_2x_bytes = STANDARD
            .decode(&png_2x_res.content[0].as_image().unwrap().data)
            .unwrap();
        let img_2x =
            image::load_from_memory_with_format(&png_2x_bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((img_2x.width(), img_2x.height()), (160, 96));

        let png_1x_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts.clone(),
                    format: ImageFormat::Png,
                    scale: Some(1.0),
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(png_1x_res.is_error, Some(true));
        let png_1x_bytes = STANDARD
            .decode(&png_1x_res.content[0].as_image().unwrap().data)
            .unwrap();
        let img_1x =
            image::load_from_memory_with_format(&png_1x_bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((img_1x.width(), img_1x.height()), (80, 48));

        let invalid_scale_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts,
                    format: ImageFormat::Png,
                    scale: Some(5.0),
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(invalid_scale_res.is_error, Some(true));

        // Unified diagram tool defaults allow_links to false across mermaid / dot / d2 / dbml
        let linked_src =
            "flowchart LR\n  A[Docs] --> B[End]\n  click A href \"https://example.com\"";
        let default_res = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: linked_src.to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(default_res.is_error, Some(true));
        let default_svg = default_res.content[0].as_text().unwrap().text.as_str();
        assert!(!default_svg.contains("<a "));

        let mut raw_map = Map::new();
        raw_map.insert("source".to_string(), Value::String(linked_src.to_string()));
        let via_render_chart = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Mermaid,
                    options: raw_map,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert!(
            !via_render_chart.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("<a ")
        );

        let allowed_res = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: linked_src.to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: Some(true),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        let allowed_svg = allowed_res.content[0].as_text().unwrap().text.as_str();
        assert!(allowed_svg.contains("<a "));

        // render_diagram supports HiDPI PNG scaling and new 2.6 languages (D2, DBML)
        for (lang, src) in [
            (DiagramLanguageParam::Mermaid, "flowchart LR\n  A --> B"),
            (DiagramLanguageParam::D2, "web -> api: HTTPS"),
            (
                DiagramLanguageParam::Dbml,
                "Table users {\n  id int [pk]\n}\nTable orders {\n  id int [pk]\n  user_id int [ref: > users.id]\n}",
            ),
        ] {
            let png_res = server
                .render_diagram(
                    rmcp::model::Extensions::default(),
                    Parameters(RenderDiagramParams {
                        language: lang,
                        source: src.to_string(),
                        theme: None,
                        dark_theme: None,
                        font_family: None,
                        width: None,
                        height: None,
                        title_text: None,
                        compact: None,
                        sketch: None,
                        text_as_paths: None,
                        animation: None,
                        allow_links: None,
                        format: ImageFormat::Png,
                        scale: Some(2.0),
                        repair: None,
                        output: None,
                        ttl: None,
                        signed_read: None,
                        short_link_id: None,
                        watermark_text: None,
                    }),
                )
                .await
                .unwrap();
            assert_ne!(png_res.is_error, Some(true));
            assert!(!png_res.content[0].as_image().unwrap().data.is_empty());
        }

        // validate_diagram reports language_mismatch and unsupported diagrams clearly
        let bad_mermaid = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: "zenuml\n  Alice->Bob: Hello".to_string(),
                font_family: None,
            }))
            .await
            .unwrap();
        let bad_mermaid_json: Value =
            serde_json::from_str(bad_mermaid.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(bad_mermaid_json["valid"], false);
        assert_eq!(bad_mermaid_json["issues"][0]["code"], "unsupported_syntax");

        let mismatch = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Dbml,
                source: "digraph { A -> B; }".to_string(),
                font_family: None,
            }))
            .await
            .unwrap();
        let mismatch_json: Value =
            serde_json::from_str(mismatch.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(mismatch_json["valid"], false);
        assert_eq!(mismatch_json["issues"][0]["code"], "language_mismatch");

        // DOT validation and allow_links safety defaults via render_diagram
        let dot_ok = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Dot,
                source: "digraph { rankdir=LR; A -> B; }".to_string(),
                font_family: None,
            }))
            .await
            .unwrap();
        let dot_ok_json: Value =
            serde_json::from_str(dot_ok.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(dot_ok_json["valid"], true);

        let dot_linked_src = "digraph { A [label=\"Docs\", URL=\"https://example.com\"]; A -> B; }";
        let dot_default_res = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Dot,
                    source: dot_linked_src.to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(dot_default_res.is_error, Some(true));
        assert!(
            !dot_default_res.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("<a ")
        );

        let dot_allowed_res = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Dot,
                    source: dot_linked_src.to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: Some(true),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert!(
            dot_allowed_res.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("<a ")
        );

        // convert_source source-only and render=true PNG paths
        let sql = "CREATE TABLE users (id INT PRIMARY KEY);\nCREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));";
        let conv_only = server
            .convert_source(
                rmcp::model::Extensions::default(),
                Parameters(ConvertSourceParams {
                    source_format: SourceFormatParam::SqlDdl,
                    input: sql.to_string(),
                    render: None,
                    theme: None,
                    font_family: None,
                    title_text: None,
                    format: ImageFormat::Png,
                    scale: None,
                    compact: None,
                    sketch: None,
                    repair: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(conv_only.is_error, Some(true));
        let conv_json: Value =
            serde_json::from_str(conv_only.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(conv_json["language"], "mermaid");
        assert!(conv_json["source"].as_str().unwrap().contains("erDiagram"));

        let conv_png = server
            .convert_source(
                rmcp::model::Extensions::default(),
                Parameters(ConvertSourceParams {
                    source_format: SourceFormatParam::SqlDdl,
                    input: sql.to_string(),
                    render: Some(true),
                    theme: Some("ant".into()),
                    font_family: None,
                    title_text: None,
                    format: ImageFormat::Png,
                    scale: Some(2.0),
                    compact: None,
                    sketch: None,
                    repair: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(conv_png.is_error, Some(true));
        assert!(!conv_png.content[0].as_image().unwrap().data.is_empty());
        assert!(
            conv_png
                .content
                .iter()
                .filter_map(|c| c.as_text())
                .any(|t| t.text.contains("erDiagram"))
        );

        let conv_sketch_svg = server
            .convert_source(
                rmcp::model::Extensions::default(),
                Parameters(ConvertSourceParams {
                    source_format: SourceFormatParam::SqlDdl,
                    input: sql.to_string(),
                    render: Some(true),
                    theme: None,
                    font_family: None,
                    title_text: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    compact: Some(true),
                    sketch: Some(true),
                    repair: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(conv_sketch_svg.is_error, Some(true));
        assert!(
            conv_sketch_svg.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("<svg")
        );
    }

    #[test]
    fn mcp_resources_cover_all_uris_and_return_not_found() {
        assert_eq!(static_resources().len(), 9);
        assert_eq!(static_resource_templates().len(), 2);

        for uri in ["charts://llms.txt", "charts://llms-full.txt"] {
            let (body, mime) =
                read_resource_content(uri).unwrap_or_else(|e| panic!("{uri}: {e:?}"));
            assert_eq!(mime, "text/markdown; charset=utf-8");
            assert!(body.contains("# charts-rs-web"));
        }

        for uri in [
            "charts://themes",
            "charts://fonts",
            "charts://maps",
            "charts://diagrams",
            "charts://sources",
            "charts://mermaid/capabilities",
            "charts://selection-guide",
            "charts://examples/bar",
            "charts://examples/dot",
            "charts://examples/c4",
            "charts://examples/d2",
            "charts://examples/dbml",
            "charts://examples/plantuml",
            "charts://examples/wavedrom",
            "charts://examples/svgbob",
            "charts://examples/stat",
            "charts://examples/timeline",
            "charts://examples/venn",
            "charts://examples/word_cloud",
            "charts://examples/multi_chart",
            "charts://examples/mermaid/flowchart",
            "charts://examples/mermaid/graph",
            "charts://examples/mermaid/gitGraph",
            "charts://examples/mermaid/journey",
            "charts://examples/mermaid/requirementDiagram",
            "charts://examples/mermaid/packet",
            "charts://examples/mermaid/C4Container",
            "charts://examples/go_mod_graph",
            "charts://examples/gomod",
        ] {
            let (body, mime) =
                read_resource_content(uri).unwrap_or_else(|e| panic!("{uri}: {e:?}"));
            assert_eq!(mime, "application/json");
            let val: Value = serde_json::from_str(&body).unwrap();
            assert!(val.is_object());
        }

        for uri in ["charts://examples/go_mod_graph", "charts://examples/gomod"] {
            let (body, _) = read_resource_content(uri).unwrap();
            let val: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(val["chart_type"], "go_mod_graph");
            assert_eq!(val["examples"][0]["id"], "sourceGoModGraph");
        }

        let (guide_body, _) = read_resource_content("charts://selection-guide").unwrap();
        let guide_val: Value = serde_json::from_str(&guide_body).unwrap();
        assert!(
            guide_val["selection_principle"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert_eq!(guide_val["core_charts"].as_array().unwrap().len(), 33);
        assert_eq!(guide_val["diagram_languages"].as_array().unwrap().len(), 8);
        assert_eq!(
            guide_val["disambiguation_rules"].as_array().unwrap().len(),
            8
        );

        let empty_type = read_resource_content("charts://examples/");
        assert!(empty_type.is_err());
        let missing = read_resource_content("charts://examples/nonexistent");
        assert!(missing.is_err());
        let missing_diag = read_resource_content("charts://examples/mermaid/zenuml");
        assert!(missing_diag.is_err());
        let unknown = read_resource_content("charts://unknown");
        assert!(unknown.is_err());
    }

    #[tokio::test]
    async fn mcp_tools_support_charts_rs_2_7_features() {
        let server = ChartServer::default();

        // 1. Venn diagram renders cleanly and rejects >3 distinct sets
        let venn_opts = serde_json::from_str::<Map<String, Value>>(
            r#"{"title_text":"Overlap","dark_theme":"dark","text_as_paths":true,"animation":true,"data":[{"sets":["A"],"value":30},{"sets":["B"],"value":25},{"sets":["A","B"],"value":10}]}"#,
        )
        .unwrap();
        let venn_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Venn,
                    options: venn_opts,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(venn_res.is_error, Some(true));
        let venn_svg = venn_res.content[0].as_text().unwrap().text.as_str();
        assert!(venn_svg.starts_with("<svg"));
        assert!(venn_svg.contains("prefers-color-scheme: dark"));

        let venn_too_many = serde_json::from_str::<Map<String, Value>>(
            r#"{"data":[{"sets":["A"],"value":10},{"sets":["B"],"value":10},{"sets":["C"],"value":10},{"sets":["D"],"value":10}]}"#,
        )
        .unwrap();
        let venn_val = server
            .validate_chart(Parameters(ValidateChartParams {
                chart_type: ChartType::Venn,
                options: venn_too_many,
            }))
            .await
            .unwrap();
        let venn_val_json: Value =
            serde_json::from_str(venn_val.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(venn_val_json["valid"], false);
        assert_eq!(venn_val_json["issues"][0]["code"], "out_of_range");

        // 2. Inline theme object with font_family triggers unknown-font warning cleanly
        let inline_theme_bad_font = json!({
            "theme": {"extends": "light", "font_family": "MissingInlineFont"},
            "x_axis_data": ["A"],
            "series_list": [{"name": "S", "data": [1]}]
        });
        let warnings = collect_font_warnings(&inline_theme_bad_font);
        assert!(warnings.iter().any(|w| w.contains("theme.font_family")));

        // 3. Mermaid journey & requirementDiagram render via render_diagram with 2.7 options
        for src in [
            "journey\n  title Onboarding\n  section Start\n    Install: 5: Dev",
            "requirementDiagram\n  requirement r1 {\n    id: 1\n    text: Fast\n    risk: low\n    verifymethod: test\n  }",
        ] {
            let res = server
                .render_diagram(
                    rmcp::model::Extensions::default(),
                    Parameters(RenderDiagramParams {
                        language: DiagramLanguageParam::Mermaid,
                        source: src.to_string(),
                        theme: Some("light".into()),
                        dark_theme: Some("dark".into()),
                        font_family: None,
                        width: None,
                        height: None,
                        title_text: None,
                        compact: Some(true),
                        sketch: None,
                        text_as_paths: Some(true),
                        animation: Some(true),
                        allow_links: None,
                        format: ImageFormat::Svg,
                        scale: None,
                        repair: None,
                        output: None,
                        ttl: None,
                        signed_read: None,
                        short_link_id: None,
                        watermark_text: None,
                    }),
                )
                .await
                .unwrap();
            assert_ne!(res.is_error, Some(true));
            let svg = res.content[0].as_text().unwrap().text.as_str();
            assert!(svg.starts_with("<svg"));
            assert!(svg.contains("prefers-color-scheme: dark"));
        }
    }

    #[tokio::test]
    async fn mcp_tools_support_charts_rs_2_8_pdf() {
        let catalog_payload = build_list_chart_types_payload();
        assert!(
            catalog_payload["runtime"]["output_formats"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "pdf")
        );

        let server = ChartServer::default();

        let assert_pdf_block = |res: &CallToolResult, expected_uri: &str| {
            assert_ne!(res.is_error, Some(true));
            let embedded = res.content[0]
                .as_resource()
                .expect("expected embedded resource block for pdf");
            match &embedded.resource {
                ResourceContents::BlobResourceContents {
                    uri,
                    mime_type,
                    blob,
                    ..
                } => {
                    assert_eq!(uri, expected_uri);
                    assert_eq!(mime_type.as_deref(), Some("application/pdf"));
                    let bytes = STANDARD.decode(blob).unwrap();
                    assert!(bytes.starts_with(b"%PDF-"));
                }
                other => panic!("expected BlobResourceContents, got {other:?}"),
            }
        };

        // 1. render_chart to vector PDF (default scale 1.0 and explicit scale 2.0)
        let bar_opts = serde_json::from_str::<Map<String, Value>>(
            r#"{"width":300,"height":180,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[10,20]}]}"#,
        )
        .unwrap();
        let pdf_chart_1x = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts.clone(),
                    format: ImageFormat::Pdf,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_pdf_block(&pdf_chart_1x, "charts://rendered/bar.pdf");

        let pdf_chart_2x = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts,
                    format: ImageFormat::Pdf,
                    scale: Some(2.0),
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_pdf_block(&pdf_chart_2x, "charts://rendered/bar.pdf");

        // 2. render_diagram to vector PDF
        let pdf_mermaid = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: "flowchart LR\n  A[Start] --> B[End]".to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Pdf,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_pdf_block(&pdf_mermaid, "charts://rendered/mermaid.pdf");

        // 3. convert_source with render=true and format=pdf
        let pdf_source = server
            .convert_source(rmcp::model::Extensions::default(), Parameters(ConvertSourceParams {
                source_format: SourceFormatParam::SqlDdl,
                input: "CREATE TABLE users (id INT PRIMARY KEY);\nCREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));".to_string(),
                render: Some(true),
                theme: None,
                font_family: None,
                title_text: None,
                format: ImageFormat::Pdf,
                scale: None,
                compact: None,
                sketch: None,
                repair: None,
            }))
            .await
            .unwrap();
        assert_pdf_block(&pdf_source, "charts://rendered/mermaid.pdf");
    }

    #[tokio::test]
    async fn mcp_ingress_normalization_repairs_injects_cjk_and_keeps_validation_strict() {
        use crate::config::ChartsConfig;

        let cjk_env = NormalizeEnv::Fixed {
            config: ChartsConfig {
                default_cjk_font: String::new(),
                default_repair: true,
            },
            loaded_fonts: vec![
                "Roboto".to_string(),
                "Noto Sans SC".to_string(),
                "Source Han Sans SC".to_string(),
            ],
        };
        let server = ChartServer::with_normalize_env(cjk_env);

        // 1. validate_chart and validate_diagram remain strictly non-repairing
        let fenced_mermaid = "```mermaid\nflowchart LR\n  开始 --> 结束\n```";
        let val_diag = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: fenced_mermaid.to_string(),
                font_family: None,
            }))
            .await
            .unwrap();
        let val_diag_json: Value =
            serde_json::from_str(val_diag.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(val_diag_json["valid"], false);
        assert!(
            !val_diag_json["warnings"].as_array().unwrap().is_empty(),
            "strict validate_diagram should report CJK font warning"
        );

        let repairable_bar = serde_json::from_str::<Map<String, Value>>(
            r#"{"width":"120","theme":"Dark","title_text":"月度销量","x_axis_data":["一月"],"series_list":[{"name":"销量","data":["120"]}]}"#,
        )
        .unwrap();
        let val_chart = server
            .validate_chart(Parameters(ValidateChartParams {
                chart_type: ChartType::Bar,
                options: repairable_bar.clone(),
            }))
            .await
            .unwrap();
        let val_chart_json: Value =
            serde_json::from_str(val_chart.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(val_chart_json["valid"], false);
        assert!(val_chart_json["issue_count"].as_u64().unwrap() >= 3);

        // 2. render_chart repairs numeric strings + theme casing + injects CJK font and reports metadata
        let rendered_bar = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: repairable_bar.clone(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(rendered_bar.is_error, Some(true));
        let bar_svg = rendered_bar.content[0].as_text().unwrap().text.as_str();
        assert!(bar_svg.contains("width=\"120\""));
        assert!(bar_svg.contains("Noto Sans SC"));
        let bar_meta: Value =
            serde_json::from_str(rendered_bar.content[1].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(bar_meta["applied_fixes_count"], 3);
        assert_eq!(bar_meta["auto_font"], "Noto Sans SC");
        assert!(bar_meta.get("warnings").is_none());

        // PNG render mentions applied fixes and auto-selected CJK font in text summary
        let rendered_png = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: repairable_bar.clone(),
                    format: ImageFormat::Png,
                    scale: Some(1.0),
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(rendered_png.is_error, Some(true));
        let png_summary = rendered_png.content[1].as_text().unwrap().text.as_str();
        assert!(png_summary.contains("Applied fixes (3):"));
        assert!(png_summary.contains("Auto-selected CJK font: Noto Sans SC"));

        // repair: Some(false) disables repair in render_chart
        let no_repair_bar = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: repairable_bar,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: Some(false),
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(no_repair_bar.is_error, Some(true));

        // 3. multi.child_charts CJK auto-font injection + repair
        let multi_opts = serde_json::from_str::<Map<String, Value>>(
            r#"{"child_charts":[{"type":"Bar","width":"200","title_text":"中文子图","x_axis_data":["甲"],"series_list":[{"name":"S","data":["120"]}]},{"type":"line","title_text":"English","x_axis_data":["A"],"series_list":[{"name":"L","data":[10]}]}]}"#,
        )
        .unwrap();
        let multi_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Multi,
                    options: multi_opts,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(multi_res.is_error, Some(true));
        let multi_svg = multi_res.content[0].as_text().unwrap().text.as_str();
        assert!(multi_svg.contains("Noto Sans SC"));
        let multi_meta: Value =
            serde_json::from_str(multi_res.content[1].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(multi_meta["auto_font"], "Noto Sans SC");
        assert!(multi_meta["applied_fixes_count"].as_u64().unwrap() >= 3);

        // 4. render_diagram strips fenced Mermaid, injects CJK font, and fails when repair=false
        let diag_ok = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: fenced_mermaid.to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(diag_ok.is_error, Some(true));
        let diag_svg = diag_ok.content[0].as_text().unwrap().text.as_str();
        assert!(diag_svg.contains("Noto Sans SC"));
        let diag_meta: Value =
            serde_json::from_str(diag_ok.content[1].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(diag_meta["applied_fixes_count"], 1);
        assert_eq!(
            diag_meta["applied_fixes"][0]["code"],
            "strip_markdown_fence"
        );
        assert_eq!(diag_meta["auto_font"], "Noto Sans SC");

        let diag_no_repair = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: fenced_mermaid.to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: Some(false),
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(diag_no_repair.is_error, Some(true));

        // 5. Custom preferred CJK font override (CHARTS_DEFAULTCJKFONT equivalent)
        let custom_server = ChartServer::with_normalize_env(NormalizeEnv::Fixed {
            config: ChartsConfig {
                default_cjk_font: "Source Han Sans SC".to_string(),
                default_repair: true,
            },
            loaded_fonts: vec![
                "Roboto".to_string(),
                "Noto Sans SC".to_string(),
                "Source Han Sans SC".to_string(),
            ],
        });
        let custom_diag = custom_server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: "flowchart LR\n  中文A --> 中文B".to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(custom_diag.is_error, Some(true));
        let custom_meta: Value =
            serde_json::from_str(custom_diag.content[1].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(custom_meta["auto_font"], "Source Han Sans SC");
    }

    #[tokio::test]
    async fn mcp_watermark_toggle_applies_path_badge_on_render_tools() {
        let wm_on = ChartServer::with_watermark(WatermarkConfig {
            enabled: true,
            text: "vicanso".to_string(),
        });
        let wm_off = ChartServer::with_watermark(WatermarkConfig {
            enabled: false,
            text: "vicanso".to_string(),
        });

        let bar_opts = json!({
            "x_axis_data": ["Jan", "Feb"],
            "series_list": [{ "name": "S", "data": [10, 20] }]
        })
        .as_object()
        .unwrap()
        .clone();
        let on_chart = wm_on
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts.clone(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        let on_svg = on_chart.content[0].as_text().unwrap().text.as_str();
        assert!(on_svg.contains("class=\"charts-wm\""));
        assert!(on_svg.contains("<path "));
        assert!(!on_svg.contains(">vicanso<"));

        let off_chart = wm_off
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts.clone(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        let off_svg = off_chart.content[0].as_text().unwrap().text.as_str();
        assert!(!off_svg.contains("charts-wm"));

        let on_diag = wm_on
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: "flowchart LR\n  A --> B".to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        let diag_svg = on_diag.content[0].as_text().unwrap().text.as_str();
        assert!(diag_svg.contains("class=\"charts-wm\""));

        let on_src = wm_on
            .convert_source(
                rmcp::model::Extensions::default(),
                Parameters(ConvertSourceParams {
                    source_format: SourceFormatParam::SqlDdl,
                    input: "CREATE TABLE users (id INT PRIMARY KEY, name TEXT);".to_string(),
                    render: Some(true),
                    format: ImageFormat::Svg,
                    scale: None,
                    theme: None,
                    font_family: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    repair: None,
                }),
            )
            .await
            .unwrap();
        let src_svg = on_src.content[0].as_text().unwrap().text.as_str();
        assert!(src_svg.contains("class=\"charts-wm\""));

        let on_png = wm_on
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts.clone(),
                    format: ImageFormat::Png,
                    scale: Some(1.0),
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(on_png.is_error, Some(true));
        let off_png = wm_off
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts,
                    format: ImageFormat::Png,
                    scale: Some(1.0),
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(off_png.is_error, Some(true));
        assert_ne!(
            on_png.content[0].as_image().unwrap().data,
            off_png.content[0].as_image().unwrap().data
        );
    }

    #[tokio::test]
    async fn mcp_short_link_and_new_tools_unit_tests() {
        use crate::config::ProKeyConfig;
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(64));
        let short_links = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                base_url: "https://mcp.example.com".to_string(),
                ..Default::default()
            },
        ));
        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig::default()));
        let server = ChartServer::new_with_services(
            short_links,
            pro_keys,
            NormalizeEnv::Runtime,
            WatermarkConfig::default(),
        );

        let mut bar_opts = Map::new();
        bar_opts.insert("title_text".to_string(), json!("Sales Q1"));
        bar_opts.insert("x_axis_data".to_string(), json!(["Jan", "Feb"]));
        bar_opts.insert(
            "series_list".to_string(),
            json!([{ "name": "Rev", "data": [10, 20] }]),
        );

        let sl_chart = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts,
                    format: ImageFormat::Png,
                    scale: None,
                    repair: None,
                    output: Some(McpOutputMode::ShortLink),
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(sl_chart.is_error, Some(true));
        let chart_payload: Value =
            serde_json::from_str(sl_chart.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert!(
            chart_payload["url"]
                .as_str()
                .unwrap()
                .starts_with("https://mcp.example.com/s/")
        );
        assert_eq!(chart_payload["format"], "png");
        assert_eq!(chart_payload["scale"], 2.0);
        assert_eq!(chart_payload["ttl"], 86_400);
        assert!(chart_payload["expires_at"].is_i64());
        assert!(
            chart_payload["markdown_image"]
                .as_str()
                .unwrap()
                .starts_with("![Sales Q1](")
        );
        assert_eq!(chart_payload["watermarked"], true);

        let sl_diag = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Mermaid,
                    source: "```mermaid\nflowchart LR\n  A --> B\n```".to_string(),
                    theme: None,
                    dark_theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: Some(McpOutputMode::ShortLink),
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(sl_diag.is_error, Some(true));
        let diag_payload: Value =
            serde_json::from_str(sl_diag.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert!(diag_payload["applied_fixes"].as_u64().unwrap() >= 1);
        assert_eq!(diag_payload["format"], "svg");

        let report_md = "# Weekly Ops\n\n```bar\n{\"width\":380,\"height\":220,\"x_axis_data\":[\"M\",\"T\"],\"series_list\":[{\"name\":\"OK\",\"data\":[9,12]}]}\n```\n\n---\n\n## Summary\n\n- All systems green\n";
        let report_pdf = server
            .render_report(
                rmcp::model::Extensions::default(),
                Parameters(RenderReportParams {
                    markdown: report_md.to_string(),
                    title: Some("Ops".to_string()),
                    theme: None,
                    font_family: None,
                    format: None,
                    scale: None,
                    quality: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                    footer_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(report_pdf.is_error, Some(true));
        let pdf_blob = report_pdf.content[0].as_resource().unwrap();
        let raw_pdf = match &pdf_blob.resource {
            ResourceContents::BlobResourceContents {
                blob, mime_type, ..
            } => {
                assert_eq!(mime_type.as_deref(), Some("application/pdf"));
                STANDARD.decode(blob).unwrap()
            }
            _ => panic!("expected blob pdf resource"),
        };
        assert!(raw_pdf.starts_with(b"%PDF-"));
        assert!(
            report_pdf.content[1]
                .as_text()
                .unwrap()
                .text
                .contains("2 page(s)")
        );

        let report_sl = server
            .render_report(
                rmcp::model::Extensions::default(),
                Parameters(RenderReportParams {
                    markdown: report_md.to_string(),
                    title: Some("Ops Card".to_string()),
                    theme: None,
                    font_family: None,
                    format: Some(ImageFormat::Png),
                    scale: Some(1.0),
                    quality: None,
                    repair: None,
                    output: Some(McpOutputMode::ShortLink),
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                    footer_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(report_sl.is_error, Some(true));
        let report_sl_json: Value =
            serde_json::from_str(report_sl.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(report_sl_json["format"], "png");
        assert!(
            report_sl_json["url"]
                .as_str()
                .unwrap()
                .starts_with("https://mcp.example.com/s/")
        );

        let tpl_inline = server
            .render_template(
                rmcp::model::Extensions::default(),
                Parameters(RenderTemplateParams {
                    preset: Some("sql_insight".to_string()),
                    template: None,
                    data: json!({
                        "query_name": "ARR by Region",
                        "summary": "SELECT region, arr FROM metrics",
                        "metric_label": "ARR ($k)",
                        "categories": ["CN", "US"],
                        "values": [420, 580]
                    }),
                    format: Some(ImageFormat::Svg),
                    scale: None,
                    quality: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                    footer_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(tpl_inline.is_error, Some(true));
        let tpl_inline_svg = tpl_inline.content[0].as_text().unwrap().text.as_str();
        assert!(tpl_inline_svg.contains("<svg"));
        assert!(tpl_inline_svg.contains("ARR by Region"));

        let tpl_weekly = server
            .render_template(
                rmcp::model::Extensions::default(),
                Parameters(RenderTemplateParams {
                    preset: Some("weekly_report".to_string()),
                    template: None,
                    data: json!({
                        "title": "Q2 Weekly",
                        "period": "2026-W18",
                        "periods": ["W1", "W2"],
                        "series": [{ "name": "Users", "data": [100, 120] }],
                        "rows": [{ "name": "API", "value": "99.9%" }]
                    }),
                    format: Some(ImageFormat::Pdf),
                    scale: None,
                    quality: None,
                    repair: None,
                    output: Some(McpOutputMode::ShortLink),
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                    footer_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(tpl_weekly.is_error, Some(true));
        let weekly_json: Value =
            serde_json::from_str(tpl_weekly.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(weekly_json["format"], "pdf");
    }

    #[tokio::test]
    async fn mcp_http_auth_watermark_and_tools_integration() {
        use crate::config::ProKeyConfig;
        use axum::http::{StatusCode, header};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(64));
        let short_links = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let pro_cfg = ProKeyConfig {
            master_secret: "mcp-test-secret".to_string(),
            ..Default::default()
        };
        let pro_keys = Arc::new(ProKeyService::new_memory(pro_cfg));
        let issued = pro_keys.issue(None, "mcp-pro", 30).await.unwrap();
        let watermark = WatermarkConfig {
            enabled: true,
            text: "vicanso".to_string(),
        };

        let app = Router::new()
            .merge(crate::controller::new_router_with_services_and_watermark(
                short_links.clone(),
                pro_keys.clone(),
                watermark.clone(),
            ))
            .nest(
                "/mcp",
                new_mcp_router_with_services_and_watermark(short_links, pro_keys, watermark),
            );

        let mcp_call = |uri: &str, bearer: Option<&str>, body: Value| {
            let mut builder = Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::HOST, "api.example.com")
                .header("x-forwarded-proto", "https")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream");
            if let Some(tok) = bearer {
                builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
            }
            builder.body(Body::from(body.to_string())).unwrap()
        };

        // 1. Bad Pro Key -> 401
        let bad_bearer = app
            .clone()
            .oneshot(mcp_call(
                "/mcp",
                Some("ck_pro_invalid"),
                json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            ))
            .await
            .unwrap();
        assert_eq!(bad_bearer.status(), StatusCode::UNAUTHORIZED);

        let bad_query = app
            .clone()
            .oneshot(mcp_call(
                "/mcp?key=ck_pro_invalid",
                None,
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            ))
            .await
            .unwrap();
        assert_eq!(bad_query.status(), StatusCode::UNAUTHORIZED);

        // 2. tools/list exposes render_report & render_template
        let list_res = app
            .clone()
            .oneshot(mcp_call(
                "/mcp",
                None,
                json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}),
            ))
            .await
            .unwrap();
        assert_eq!(list_res.status(), StatusCode::OK);
        let list_json: Value =
            serde_json::from_slice(&list_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let tool_names: Vec<&str> = list_json["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(tool_names.contains(&"render_report"));
        assert!(tool_names.contains(&"render_template"));

        // 3. Free call includes watermark; Pro Bearer removes watermark
        let chart_call = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "render_chart",
                "arguments": {
                    "chart_type": "bar",
                    "format": "svg",
                    "options": {
                        "x_axis_data": ["A", "B"],
                        "series_list": [{ "name": "S", "data": [1, 2] }]
                    }
                }
            }
        });
        let free_res = app
            .clone()
            .oneshot(mcp_call("/mcp", None, chart_call.clone()))
            .await
            .unwrap();
        assert_eq!(free_res.status(), StatusCode::OK);
        let free_json: Value =
            serde_json::from_slice(&free_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let free_svg = free_json["result"]["content"][0]["text"].as_str().unwrap();
        assert!(free_svg.contains("class=\"charts-wm\""));

        let pro_res = app
            .clone()
            .oneshot(mcp_call("/mcp", Some(issued.pro_key.as_str()), chart_call))
            .await
            .unwrap();
        assert_eq!(pro_res.status(), StatusCode::OK);
        let pro_json: Value =
            serde_json::from_slice(&pro_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let pro_svg = pro_json["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!pro_svg.contains("class=\"charts-wm\""));

        // 4. ?key=<pro_key> also unlocks Pro tier (unwatermarked convert_source render=true)
        let src_call = json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "convert_source",
                "arguments": {
                    "source_format": "sql_ddl",
                    "input": "CREATE TABLE items (id INT PRIMARY KEY);",
                    "render": true,
                    "format": "svg"
                }
            }
        });
        let query_pro_res = app
            .clone()
            .oneshot(mcp_call(
                &format!("/mcp?key={}", issued.pro_key),
                None,
                src_call,
            ))
            .await
            .unwrap();
        assert_eq!(query_pro_res.status(), StatusCode::OK);
        let query_pro_json: Value = serde_json::from_slice(
            &query_pro_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert!(
            !query_pro_json["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("class=\"charts-wm\"")
        );

        // 5. Pro render_chart with output: short_link resolves host/proto, signed_read, 30d TTL & serves unwatermarked /s/{id}
        let sl_call = json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "render_chart",
                "arguments": {
                    "chart_type": "bar",
                    "format": "svg",
                    "output": "short_link",
                    "ttl": 2_592_000,
                    "signed_read": true,
                    "options": {
                        "x_axis_data": ["A", "B"],
                        "series_list": [{ "name": "S", "data": [1, 2] }]
                    }
                }
            }
        });
        let sl_http_res = app
            .clone()
            .oneshot(mcp_call("/mcp", Some(issued.pro_key.as_str()), sl_call))
            .await
            .unwrap();
        assert_eq!(sl_http_res.status(), StatusCode::OK);
        let sl_rpc_json: Value =
            serde_json::from_slice(&sl_http_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let sl_meta: Value = serde_json::from_str(
            sl_rpc_json["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(sl_meta["watermarked"], false);
        assert_eq!(sl_meta["signed_read"], true);
        assert_eq!(sl_meta["ttl"], 2_592_000);
        assert!(
            sl_meta["url"]
                .as_str()
                .unwrap()
                .starts_with("https://api.example.com/s/")
        );
        let path = sl_meta["path"].as_str().unwrap();
        let fetched = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(fetched.status(), StatusCode::OK);
        let fetched_svg = String::from_utf8(
            fetched
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!fetched_svg.contains("class=\"charts-wm\""));

        // 6. HTTP /mcp tools/call render_template & render_report
        let tpl_call = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "render_template",
                "arguments": {
                    "preset": "sql_insight",
                    "data": {
                        "query_name": "Revenue by Region",
                        "summary": "SELECT region, rev FROM sales",
                        "metric_label": "Revenue",
                        "categories": ["East", "West"],
                        "values": [99, 85]
                    },
                    "format": "svg"
                }
            }
        });
        let tpl_res = app
            .clone()
            .oneshot(mcp_call("/mcp", Some(issued.pro_key.as_str()), tpl_call))
            .await
            .unwrap();
        assert_eq!(tpl_res.status(), StatusCode::OK);
        let tpl_json: Value =
            serde_json::from_slice(&tpl_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_ne!(tpl_json["result"]["isError"], true);
        let tpl_svg = tpl_json["result"]["content"][0]["text"].as_str().unwrap();
        assert!(tpl_svg.contains("<svg"));
        assert!(!tpl_svg.contains("class=\"charts-wm\""));

        let rep_call = json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "render_report",
                "arguments": {
                    "markdown": "# Summary\n\n```bar\n{\"width\":360,\"height\":200,\"x_axis_data\":[\"A\",\"B\"],\"series_list\":[{\"name\":\"N\",\"data\":[3,5]}]}\n```\n",
                    "format": "pdf"
                }
            }
        });
        let rep_res = app
            .oneshot(mcp_call("/mcp", Some(issued.pro_key.as_str()), rep_call))
            .await
            .unwrap();
        assert_eq!(rep_res.status(), StatusCode::OK);
        let rep_json: Value =
            serde_json::from_slice(&rep_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_ne!(rep_json["result"]["isError"], true);
        let rep_blob = rep_json["result"]["content"][0]["resource"]["blob"]
            .as_str()
            .unwrap();
        assert!(STANDARD.decode(rep_blob).unwrap().starts_with(b"%PDF-"));
    }

    #[tokio::test]
    async fn mcp_tools_support_charts_rs_2_9_features() {
        use crate::config::ChartsConfig;

        let server = ChartServer::default();
        let themes_before = charts_rs::list_registered_themes();

        // 1. render_diagram accepts inline theme and dark_theme override objects
        let inline_diagram = server
            .render_diagram(
                rmcp::model::Extensions::default(),
                Parameters(RenderDiagramParams {
                    language: DiagramLanguageParam::Dot,
                    source: "digraph G {\n  A -> B;\n}".to_string(),
                    theme: Some(ThemeParam::Inline(
                        serde_json::from_str::<Map<String, Value>>(
                            r##"{"extends":"light","background_color":"#f8fafc"}"##,
                        )
                        .unwrap(),
                    )),
                    dark_theme: Some(ThemeParam::Inline(
                        serde_json::from_str::<Map<String, Value>>(
                            r##"{"extends":"dark","background_color":"#020617"}"##,
                        )
                        .unwrap(),
                    )),
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    text_as_paths: None,
                    animation: None,
                    allow_links: None,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(inline_diagram.is_error, Some(true));
        let inline_svg = inline_diagram.content[0].as_text().unwrap().text.as_str();
        assert!(inline_svg.contains("@media (prefers-color-scheme: dark)"));
        assert!(inline_svg.to_ascii_lowercase().contains("#020617"));
        assert_eq!(themes_before, charts_rs::list_registered_themes());

        // 2. Newly exposed 2.9.0 chart options: horizontal_bar `radius` and pie `avoid_label_overlap`
        let hbar_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::HorizontalBar,
                    options: serde_json::from_str::<Map<String, Value>>(
                        r#"{"radius":6,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[10,20]}]}"#,
                    )
                    .unwrap(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(hbar_res.is_error, Some(true));
        assert!(
            hbar_res.content[0]
                .as_text()
                .unwrap()
                .text
                .starts_with("<svg")
        );

        let pie_res = server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Pie,
                    options: serde_json::from_str::<Map<String, Value>>(
                        r#"{"rose_type":false,"avoid_label_overlap":true,"series_list":[{"name":"A","data":[40]},{"name":"B","data":[30]},{"name":"C","data":[2]}]}"#,
                    )
                    .unwrap(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(pie_res.is_error, Some(true));
        assert!(
            pie_res.content[0]
                .as_text()
                .unwrap()
                .text
                .starts_with("<svg")
        );

        // 3. Isolated ChartEnv scopes list_chart_types, get_chart_schema, and render_chart
        let mut chart_env = charts_rs::ChartEnv::new();
        let mut brand_theme = (*charts_rs::get_theme("light")).clone();
        brand_theme.background_color = "#122436".into();
        brand_theme.is_light = false;
        chart_env.add_theme("mcp_env_theme", brand_theme);
        chart_env
            .register_geo_json(
                "mcp_env_map",
                json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {"name": "EnvRegion"},
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0], [0.0, 5.0], [0.0, 0.0]]]
                        }
                    }]
                }),
            )
            .unwrap();

        let scoped_server = ChartServer::with_normalize_env(NormalizeEnv::with_chart_env(
            ChartsConfig::default(),
            chart_env,
        ));

        let listed = scoped_server.list_chart_types().await.unwrap();
        let listed_json: Value =
            serde_json::from_str(listed.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert!(
            listed_json["runtime"]["themes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "mcp_env_theme")
        );
        assert!(
            listed_json["runtime"]["maps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["name"] == "mcp_env_map")
        );

        let schema_res = scoped_server
            .get_chart_schema(Parameters(GetChartSchemaParams {
                chart_type: ChartType::Map,
                level: SchemaLevelParam::Essential,
                diagram_type: None,
            }))
            .await
            .unwrap();
        let schema_json: Value =
            serde_json::from_str(schema_res.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert!(
            schema_json["runtime"]["themes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "mcp_env_theme")
        );
        assert!(
            schema_json["registered_maps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["name"] == "mcp_env_map")
        );

        let rendered_map = scoped_server
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Map,
                    options: serde_json::from_str::<Map<String, Value>>(
                        r#"{"theme":"mcp_env_theme","geo_json":"mcp_env_map","data":[["EnvRegion",88]]}"#,
                    )
                    .unwrap(),
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: None,
                }),
            )
            .await
            .unwrap();
        assert_ne!(rendered_map.is_error, Some(true));
        let map_svg = rendered_map.content[0].as_text().unwrap().text.as_str();
        assert!(map_svg.to_ascii_lowercase().contains("#122436"));

        assert!(
            !charts_rs::list_registered_themes()
                .iter()
                .any(|t| t == "mcp_env_theme")
        );
        assert!(
            !charts_rs::list_geo_json()
                .iter()
                .any(|m| m == "mcp_env_map")
        );
    }

    #[tokio::test]
    async fn mcp_fixed_short_link_upsert_and_white_label_branding() {
        use crate::config::ProKeyConfig;
        use axum::http::{StatusCode, header};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(64));
        let short_links = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig {
            master_secret: "mcp-fixed-secret".to_string(),
            free_rpm: 0,
            pro_rpm: 0,
            ..Default::default()
        }));
        let key_a = pro_keys.issue(Some("mcp_a"), "MCP A", 30).await.unwrap();
        let key_b = pro_keys.issue(Some("mcp_b"), "MCP B", 30).await.unwrap();
        let wm_on = WatermarkConfig {
            enabled: true,
            text: "vicanso".to_string(),
        };

        let app = Router::new()
            .merge(crate::controller::new_router_with_services_and_watermark(
                short_links.clone(),
                pro_keys.clone(),
                wm_on.clone(),
            ))
            .nest(
                "/mcp",
                new_mcp_router_with_services_and_watermark(
                    short_links.clone(),
                    pro_keys.clone(),
                    wm_on,
                ),
            );

        let mcp_call = |bearer: Option<&str>, body: Value| {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "mcp.example.com")
                .header("x-forwarded-proto", "https")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream");
            if let Some(tok) = bearer {
                builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
            }
            builder.body(Body::from(body.to_string())).unwrap()
        };

        let call_tool = |id: i64, name: &str, args: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": args,
                }
            })
        };

        // 1. Free caller rejected on short_link_id and custom watermark_text
        for (idx, args) in [
            json!({
                "chart_type": "bar",
                "short_link_id": "mcp-kpi",
                "options": { "x_axis_data": ["A"], "series_list": [{ "name": "S", "data": [1] }] }
            }),
            json!({
                "chart_type": "bar",
                "format": "svg",
                "watermark_text": "Acme",
                "options": { "x_axis_data": ["A"], "series_list": [{ "name": "S", "data": [1] }] }
            }),
        ]
        .into_iter()
        .enumerate()
        {
            let res = app
                .clone()
                .oneshot(mcp_call(
                    None,
                    call_tool(idx as i64 + 1, "render_chart", args),
                ))
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let rpc: Value =
                serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(rpc["result"]["isError"], true);
            assert!(
                rpc["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("Pro Key")
            );
        }

        // 2. Pro Key A creates fixed short link via render_chart and updates in place via render_diagram
        let create_res = app
            .clone()
            .oneshot(mcp_call(
                Some(&key_a.pro_key),
                call_tool(
                    10,
                    "render_chart",
                    json!({
                        "chart_type": "bar",
                        "format": "svg",
                        "short_link_id": "mcp-kpi",
                        "watermark_text": "MCP Brand",
                        "options": { "x_axis_data": ["Mon"], "series_list": [{ "name": "S", "data": [5] }] }
                    }),
                ),
            ))
            .await
            .unwrap();
        let create_rpc: Value =
            serde_json::from_slice(&create_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_ne!(create_rpc["result"]["isError"], true);
        let create_meta: Value =
            serde_json::from_str(create_rpc["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(create_meta["id"], "mcp-kpi");
        assert_eq!(create_meta["revision"], 1);
        assert_eq!(create_meta["is_fixed"], true);
        assert_eq!(create_meta["updated"], false);
        assert_eq!(create_meta["watermark_text"], "MCP Brand");

        let update_res = app
            .clone()
            .oneshot(mcp_call(
                Some(&key_a.pro_key),
                call_tool(
                    11,
                    "render_diagram",
                    json!({
                        "language": "mermaid",
                        "source": "flowchart LR\n  A --> B",
                        "format": "svg",
                        "short_link_id": "mcp-kpi",
                        "watermark_text": "MCP Brand v2"
                    }),
                ),
            ))
            .await
            .unwrap();
        let update_rpc: Value =
            serde_json::from_slice(&update_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_ne!(update_rpc["result"]["isError"], true);
        let update_meta: Value =
            serde_json::from_str(update_rpc["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(update_meta["id"], "mcp-kpi");
        assert_eq!(update_meta["revision"], 2);
        assert_eq!(update_meta["is_fixed"], true);
        assert_eq!(update_meta["updated"], true);
        assert_eq!(update_meta["watermark_text"], "MCP Brand v2");

        // 3. Pro Key B cannot overwrite Pro Key A's fixed link
        let steal_res = app
            .clone()
            .oneshot(mcp_call(
                Some(&key_b.pro_key),
                call_tool(
                    12,
                    "render_chart",
                    json!({
                        "chart_type": "bar",
                        "short_link_id": "mcp-kpi",
                        "options": { "x_axis_data": ["A"], "series_list": [{ "name": "S", "data": [9] }] }
                    }),
                ),
            ))
            .await
            .unwrap();
        let steal_rpc: Value =
            serde_json::from_slice(&steal_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(steal_rpc["result"]["isError"], true);

        // 4. Pro Key render_report (inline SVG with watermark_text + footer_text) and render_template (fixed link)
        let rep_res = app
            .clone()
            .oneshot(mcp_call(
                Some(&key_a.pro_key),
                call_tool(
                    13,
                    "render_report",
                    json!({
                        "markdown": "# MCP Report\n\nAll green.",
                        "format": "svg",
                        "watermark_text": "RepWM",
                        "footer_text": "RepFooter"
                    }),
                ),
            ))
            .await
            .unwrap();
        let rep_rpc: Value =
            serde_json::from_slice(&rep_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let rep_svg = rep_rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(rep_svg.contains("class=\"charts-wm\""));
        assert!(rep_svg.contains("RepFooter"));

        let tpl_res = app
            .clone()
            .oneshot(mcp_call(
                Some(&key_a.pro_key),
                call_tool(
                    14,
                    "render_template",
                    json!({
                        "preset": "weekly_report",
                        "format": "svg",
                        "short_link_id": "mcp-weekly",
                        "watermark_text": "TplWM",
                        "footer_text": "TplFooter",
                        "data": {
                            "title": "Q3 Weekly",
                            "period": "2026-W30",
                            "periods": ["W1", "W2"],
                            "series": [{ "name": "Users", "data": [10, 20] }],
                            "rows": [{ "name": "API", "value": "99.9%" }]
                        }
                    }),
                ),
            ))
            .await
            .unwrap();
        let tpl_rpc: Value =
            serde_json::from_slice(&tpl_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_ne!(tpl_rpc["result"]["isError"], true);
        let tpl_meta: Value =
            serde_json::from_str(tpl_rpc["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(tpl_meta["id"], "mcp-weekly");
        assert_eq!(tpl_meta["revision"], 1);
        assert_eq!(tpl_meta["is_fixed"], true);

        let fetched_tpl = app
            .oneshot(
                Request::builder()
                    .uri("/s/mcp-weekly.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let fetched_tpl_svg = String::from_utf8(
            fetched_tpl
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(fetched_tpl_svg.contains("TplFooter"));
        assert!(fetched_tpl_svg.contains("class=\"charts-wm\""));

        // 5. Self-hosted --no-watermark unlocks watermark_text without Pro Key on MCP
        let server_no_wm = ChartServer::new_with_services(
            short_links,
            pro_keys,
            NormalizeEnv::Runtime,
            WatermarkConfig {
                enabled: false,
                text: "vicanso".to_string(),
            },
        );
        let mut bar_opts = Map::new();
        bar_opts.insert("x_axis_data".to_string(), json!(["A"]));
        bar_opts.insert(
            "series_list".to_string(),
            json!([{ "name": "S", "data": [1] }]),
        );
        let free_selfhost = server_no_wm
            .render_chart(
                rmcp::model::Extensions::default(),
                Parameters(RenderChartParams {
                    chart_type: ChartType::Bar,
                    options: bar_opts,
                    format: ImageFormat::Svg,
                    scale: None,
                    repair: None,
                    output: None,
                    ttl: None,
                    signed_read: None,
                    short_link_id: None,
                    watermark_text: Some("SelfHost".to_string()),
                }),
            )
            .await
            .unwrap();
        assert_ne!(free_selfhost.is_error, Some(true));
        assert!(
            free_selfhost.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("class=\"charts-wm\"")
        );
    }
}
