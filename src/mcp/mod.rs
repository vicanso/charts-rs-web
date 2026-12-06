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
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

use crate::cache;
use crate::config::{must_new_mcp_config, must_new_render_limits};
use crate::controller::{
    DEFAULT_MCP_SCALE, FormatType, encode_svg_owned, extract_and_strip_scale, normalize_chart_type,
    validate_scale,
};
use crate::examples::{self, ExampleItem};
use crate::llms;
use crate::maps;

fn server_instructions() -> String {
    format!(
        "Pure-Rust charting & diagram SVG/raster renderer (`charts-rs` {}). \
Workflow: (1) Call `list_chart_types` (or read `charts://` resources) to inspect all {} supported chart types (including `multi` and 8 diagram DSLs: `mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`), 10 deterministic source-format transpilers (`sources`), live themes, loaded fonts, registered GeoJSON maps, and limits. \
(2) Call `get_chart_schema` (default `essential`) for the chosen `chart_type` to get its JSON Schema with live `theme`/`font_family`/`geo_json` enums, capabilities (`diagram_capabilities`), and curated examples; pass `diagram_type` with `chart_type: \"mermaid\"` to filter the {} canonical Mermaid examples (including Mermaid C4). \
(3) Call `render_chart` for JSON charts or `validate_diagram` / `render_diagram` for diagram source text, or `convert_source` to transpile SQL DDL / OpenAPI / JSON Schema / GraphQL / Protobuf / Markdown / Cargo / Go / npm lockfiles into Mermaid or DOT. Raster formats default to `scale: 2` (range `1`–`4`) and lossless RGBA PNG (`quality: 0`); `allow_links` defaults to `false` across all diagram languages. \
Important: If the chart contains Chinese/Japanese/Korean (CJK) text, set `font_family` to a loaded CJK font (e.g. `Noto Sans SC`); otherwise `charts-rs` silently falls back to `Roboto` for text measurement and rasterized PNGs may miss CJK glyphs. \
For whole-service/HTTP API documentation rather than single-chart rendering, read MCP resources `charts://llms.txt` (concise guide) or `charts://llms-full.txt` (complete reference); prefer `list_chart_types` and `get_chart_schema` for normal rendering to keep context compact.",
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
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl From<ImageFormat> for FormatType {
    fn from(value: ImageFormat) -> Self {
        match value {
            ImageFormat::Svg => FormatType::Svg,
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
    /// Chart type name (e.g. "bar", "line", "pie", "stat", "timeline", "word_cloud", "map", "multi", "mermaid", "dot", "c4", "d2", "dbml", "plantuml", "wavedrom", "svgbob").
    chart_type: ChartType,
    /// Schema detail level: "essential" (compact, default) or "full" (all styling keys).
    #[serde(default)]
    level: SchemaLevelParam,
    /// Optional Mermaid diagram keyword (e.g. "sequenceDiagram", "erDiagram", "gitGraph", "C4Container") to filter returned Mermaid examples when chart_type is "mermaid".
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

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderChartParams {
    /// Chart type to render.
    chart_type: ChartType,
    /// Chart JSON options object. Call `get_chart_schema` first to see accepted keys and examples.
    options: Map<String, Value>,
    /// Output format: "png" (default), "jpeg", "webp", or "svg" (returned as text).
    #[serde(default)]
    format: ImageFormat,
    /// Optional raster pixel scale factor in 1.0..=4.0 (default 2.0 for crisp HiDPI PNG/JPEG/WebP; ignored for SVG).
    #[serde(default)]
    scale: Option<f32>,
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

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderDiagramParams {
    /// Explicit diagram language slug or alias ("mermaid", "dot", "dbml", "wavedrom", "svgbob", "plantuml", "c4", "d2").
    language: DiagramLanguageParam,
    /// Diagram source text.
    source: String,
    /// Optional theme name (e.g. "light", "dark", "grafana", "shadcn").
    #[serde(default)]
    theme: Option<String>,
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
    /// Whether click/URL directives emit SVG `<a href>` links. Defaults to `false` for untrusted input safety.
    #[serde(default)]
    allow_links: Option<bool>,
    /// Output format: "png" (default), "jpeg", "webp", or "svg".
    #[serde(default)]
    format: ImageFormat,
    /// Optional raster pixel scale factor in 1.0..=4.0 (default 2.0 for crisp HiDPI PNG/JPEG/WebP; ignored for SVG).
    #[serde(default)]
    scale: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ConvertSourceParams {
    /// Deterministic source format slug ("sql_ddl", "markdown_outline", "json", "open_api", "json_schema", "graphql_sdl", "protobuf", "cargo_metadata", "go_mod_graph", "package_lock").
    source_format: SourceFormatParam,
    /// Raw structured input text or JSON document to transpile into Mermaid or Graphviz DOT source.
    input: String,
    /// Set true to also render the transpiled diagram to an image/SVG (default: false, returns converted source only).
    #[serde(default)]
    render: Option<bool>,
    /// Optional theme name when `render` is true.
    #[serde(default)]
    theme: Option<String>,
    /// Optional font family when `render` is true.
    #[serde(default)]
    font_family: Option<String>,
    /// Optional title text when `render` is true.
    #[serde(default)]
    title_text: Option<String>,
    /// Output format when `render` is true: "png" (default), "jpeg", "webp", or "svg".
    #[serde(default)]
    format: ImageFormat,
    /// Optional raster pixel scale factor in 1.0..=4.0 when `render` is true (default 2.0; ignored for SVG).
    #[serde(default)]
    scale: Option<f32>,
}

#[derive(Serialize)]
pub(crate) struct SelectionGuideEntry {
    pub(crate) intent_or_variant: &'static str,
    pub(crate) chart_type: &'static str,
    pub(crate) key_options: &'static [&'static str],
    pub(crate) note: &'static str,
}

pub(crate) const CHART_SELECTION_GUIDE: &[SelectionGuideEntry] = &[
    SelectionGuideEntry {
        intent_or_variant: "Grouped, stacked, 100% stacked, lollipop, bar+line mixin, error bars",
        chart_type: "bar",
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
        intent_or_variant: "Horizontal ranking bars & dumbbell range comparison",
        chart_type: "horizontal_bar",
        key_options: &[
            "x_axis_data",
            "series_list",
            "bar_style",
            "series_label_position",
        ],
        note: "Categories sit along the left axis; set `bar_style: \"dumbbell\"` with 2 series for connected range dots.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Trend, area fill, step line, confidence band, bump (ranking), slope, time axis",
        chart_type: "line",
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
        note: "Use `x_axis_values` for numeric/date x axes; `end_label: \"both\"` + `end_label_formatter` creates slope charts.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Pie, doughnut, half-doughnut, nested rings, Nightingale rose",
        chart_type: "pie",
        key_options: &[
            "series_list",
            "rose_type",
            "inner_radius",
            "end_angle",
            "ring",
        ],
        note: "Note `rose_type` defaults to `true`; set `rose_type: false` for proportional-angle pie/donut.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Scatter, bubble, regression fit, density contours, marginal histograms",
        chart_type: "scatter",
        key_options: &["series_list", "bubble", "regression", "contour", "marginal"],
        note: "`series_list[].data` is a flat list of `[x, y, ...]` pairs (or `[x, y, size, ...]` triples when `bubble: true`).",
    },
    SelectionGuideEntry {
        intent_or_variant: "Box plot quartiles & kernel-density violin distribution",
        chart_type: "box_plot",
        key_options: &["x_axis_data", "box_series", "violin_series", "box_style"],
        note: "Use `box_series` (`[min, q1, median, q3, max]`) or `violin_series` / `box_style: \"violin\"` for raw distribution samples.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Financial candlestick & OHLC bars",
        chart_type: "candlestick",
        key_options: &["x_axis_data", "series_list", "candlestick_style"],
        note: "`data` packs 4 numbers per category: open, close, lowest, highest.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Matrix heatmap, stepped color classes, punch card",
        chart_type: "heatmap",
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
        intent_or_variant: "Dial gauge, segmented threshold gauge, multi-ring progress",
        chart_type: "gauge",
        key_options: &["series_list", "thresholds", "multi_ring", "min", "max"],
        note: "`multi_ring: true` renders concentric progress rings for multiple series.",
    },
    SelectionGuideEntry {
        intent_or_variant: "KPI stat cards with deltas & inline sparklines",
        chart_type: "stat",
        key_options: &[
            "items",
            "columns",
            "sparkline_type",
            "value_formatter",
            "delta_formatter",
        ],
        note: "Each entry in `items` accepts `label`, `value` or `value_text`, `unit`, `delta`, `delta_label`, and `sparkline`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "KPI measure vs target & qualitative ranges",
        chart_type: "bullet",
        key_options: &["bullets", "label_show", "range_colors"],
        note: "Each entry in `bullets` has `name`, `value`, `target`, and `ranges`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Horizontal milestone, roadmap, or incident timeline",
        chart_type: "timeline",
        key_options: &["periods", "period_gap", "event_gap"],
        note: "Each period in `periods` has `label`, `events` (strings), optional `section` grouping, and `color`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Polygon or circular multi-axis radar",
        chart_type: "radar",
        key_options: &["indicators", "series_list", "shape"],
        note: "Set `shape: \"circle\"` for concentric circular web.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Keyword frequency & tag cloud",
        chart_type: "word_cloud",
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
        intent_or_variant: "Data table & inline cell sparklines",
        chart_type: "table",
        key_options: &["data", "sparkline_type", "text_aligns", "cell_styles"],
        note: "First row of `data` is the header; any cell set to a `number[]` array renders an inline sparkline.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Choropleth map, geo bubble overlay & origin-destination flows",
        chart_type: "map / lines",
        key_options: &[
            "geo_json",
            "data",
            "points",
            "point_label_show",
            "lines",
            "projection",
        ],
        note: "Pass a registered map name from `charts://maps` as `geo_json`; `points` overlays proportional geo scatter/bubbles.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Hierarchy (treemap, sunburst, orthogonal/radial tree) & flows (sankey, chord, graph)",
        chart_type: "treemap / sunburst / tree / sankey / chord / graph",
        key_options: &["series_data", "nodes", "links", "layout", "orient"],
        note: "`tree` supports `layout: \"radial\"`; `sankey` supports `orient: \"vertical\"`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Stacked, aligned, or multi-column grid composite dashboard",
        chart_type: "multi",
        key_options: &["child_charts", "columns", "align_plots", "gap", "row_gap"],
        note: "Set `columns` + per-child `col_span` for CSS-grid-like dashboards, or explicit `x`/`y` / `align_plots`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Annotations, source line, point markers, y-axis decimals, or hand-drawn sketch look",
        chart_type: "(any chart)",
        key_options: &["texts", "mark_points", "axis_precision", "sketch"],
        note: "`axis_precision` (`0`–`20`) fixes y-axis/parallel decimal places; `sketch: true` or `{\"roughness\", \"seed\"}` adds hand-drawn styling.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Flowchart, sequence, state, class, ER, C4, timeline, kanban, packet, gitGraph, block, architecture",
        chart_type: "mermaid",
        key_options: &[
            "source",
            "allow_links",
            "theme",
            "theme_variables",
            "font_family",
            "sketch",
        ],
        note: "Supports 24 canonical diagrams (including Mermaid C4) + 10 aliases, `themeVariables`, and `look: handDrawn`. Prefer `render_diagram(language=\"mermaid\")`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "Graphviz DOT directed (`digraph`) & undirected (`graph`) architecture/network topologies",
        chart_type: "dot",
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Layered Sugiyama (`digraph` with clusters, `record`/HTML `<table>` ports) & force/circular (`graph`, `layout=neato|fdp|circo`). Prefer `render_diagram(language=\"dot\")`.",
    },
    SelectionGuideEntry {
        intent_or_variant: "C4 software architecture (Structurizr DSL, Mermaid C4, PlantUML C4) at context/container/component/deployment levels",
        chart_type: "c4",
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Supports Structurizr `workspace`, `C4Context`/`C4Container`/`C4Component`/`C4Dynamic`/`C4Deployment`, and PlantUML C4 stdlib macros (`allow_links` default `false`).",
    },
    SelectionGuideEntry {
        intent_or_variant: "D2 declarative system architecture, nested containers, SQL tables (`sql_table`) & class blocks",
        chart_type: "d2",
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Pure-Rust D2 renderer supporting 21 shapes, crow's-foot arrowheads, dashed strokes, 3D stores, and style classes.",
    },
    SelectionGuideEntry {
        intent_or_variant: "DBML database entity-relationship schemas (`Table`, `Ref`, `Enum`, `TableGroup`, `Project`)",
        chart_type: "dbml",
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Parses tables, PK/UK/FK indexes, enums, table groups, and schemas directly into an ER diagram SVG.",
    },
    SelectionGuideEntry {
        intent_or_variant: "PlantUML sequence, class/object, activity (swimlanes/fork), state, component, mindmap, WBS & Gantt",
        chart_type: "plantuml",
        key_options: &["source", "allow_links", "theme", "font_family", "sketch"],
        note: "Supports `@startuml`, `@startmindmap`, `@startwbs`, `@startgantt`, plus C4 stdlib macros (`!include <C4/C4_*>`).",
    },
    SelectionGuideEntry {
        intent_or_variant: "Hardware digital timing waveforms (`signal`) & register bitfields (`reg`) via WaveJSON",
        chart_type: "wavedrom",
        key_options: &["source", "theme", "font_family", "sketch"],
        note: "Accepts WaveDrom WaveJSON (`{ signal: [...] }` or `{ reg: [...] }`, including unquoted JS object keys and single quotes).",
    },
    SelectionGuideEntry {
        intent_or_variant: "ASCII & Unicode box-and-arrow diagrams (`svgbob` / `bob`)",
        chart_type: "svgbob",
        key_options: &["source", "theme", "font_family", "sketch"],
        note: "Converts ASCII boxes, Unicode box-drawing characters, intersections, and arrows into smooth crisp SVG paths.",
    },
];

pub(crate) fn sorted_themes() -> Vec<String> {
    let mut themes = charts_rs::list_theme_name();
    themes.sort_unstable();
    themes
}

pub(crate) fn loaded_fonts() -> Vec<String> {
    let mut families = charts_rs::get_font_families().unwrap_or_default();
    if let Some(idx) = families
        .iter()
        .position(|f| f == charts_rs::DEFAULT_FONT_FAMILY)
    {
        let default_font = families.remove(idx);
        families.insert(0, default_font);
    }
    families
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{3040}'..='\u{309F}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{AC00}'..='\u{D7AF}'
    )
}

fn contains_cjk(value: &Value) -> bool {
    match value {
        Value::String(s) => s.chars().any(is_cjk_char),
        Value::Array(arr) => arr.iter().any(contains_cjk),
        Value::Object(map) => map.values().any(contains_cjk),
        _ => false,
    }
}

fn collect_explicit_fonts(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    if let Some(obj) = value.as_object() {
        if let Some(font) = obj
            .get("font_family")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let p = if path.is_empty() {
                "font_family".to_string()
            } else {
                format!("{path}.font_family")
            };
            out.push((p, font.to_string()));
        }
        if let Some(children) = obj.get("child_charts").and_then(|v| v.as_array()) {
            for (idx, child) in children.iter().enumerate() {
                let child_path = if path.is_empty() {
                    format!("child_charts[{idx}]")
                } else {
                    format!("{path}.child_charts[{idx}]")
                };
                collect_explicit_fonts(child, &child_path, out);
            }
        }
    }
}

fn has_non_default_cjk_risk(value: &Value, loaded: &[String]) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if let Some(children) = obj.get("child_charts").and_then(|v| v.as_array()) {
        return children
            .iter()
            .any(|child| has_non_default_cjk_risk(child, loaded));
    }
    if !contains_cjk(value) {
        return false;
    }
    let font = obj
        .get("font_family")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match font {
        None => true,
        Some(name) => {
            name.eq_ignore_ascii_case(charts_rs::DEFAULT_FONT_FAMILY)
                && loaded
                    .iter()
                    .any(|f| !f.eq_ignore_ascii_case(charts_rs::DEFAULT_FONT_FAMILY))
        }
    }
}

pub(crate) fn collect_font_warnings(value: &Value) -> Vec<String> {
    let loaded = loaded_fonts();
    let mut warnings = Vec::new();
    let mut explicit = Vec::new();
    collect_explicit_fonts(value, "", &mut explicit);
    let mut seen_unknown = BTreeSet::new();

    for (path, font) in explicit {
        let is_loaded = loaded.iter().any(|f| f.eq_ignore_ascii_case(&font));
        if !is_loaded && seen_unknown.insert(format!("{path}:{font}")) {
            warnings.push(format!(
                "`{path}` is set to \"{font}\", which is not loaded on this server; \
                 charts-rs silently falls back to \"{}\" for text measurement. Loaded fonts: [{}].",
                charts_rs::DEFAULT_FONT_FAMILY,
                loaded.join(", ")
            ));
        }
    }

    if has_non_default_cjk_risk(value, &loaded) {
        let non_default: Vec<&str> = loaded
            .iter()
            .map(String::as_str)
            .filter(|f| !f.eq_ignore_ascii_case(charts_rs::DEFAULT_FONT_FAMILY))
            .collect();
        if non_default.is_empty() {
            warnings.push(format!(
                "CJK characters detected while only \"{}\" is loaded; text width measurement \
                 and raster output may miss CJK glyphs unless a CJK font is loaded via CHARTS_FONT_PATH.",
                charts_rs::DEFAULT_FONT_FAMILY
            ));
        } else {
            warnings.push(format!(
                "CJK characters detected without a non-default `font_family` (falling back to \"{}\"). \
                 Set `font_family` to a loaded CJK font such as \"{}\" (for `multi`, set it on each child chart).",
                charts_rs::DEFAULT_FONT_FAMILY,
                non_default.join("\", \"")
            ));
        }
    }

    warnings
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
        theme_prop.insert("enum".to_string(), json!(themes));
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
        "selection_and_variant_guide": CHART_SELECTION_GUIDE,
        "runtime": {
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
            "themes": themes,
            "fonts": fonts,
            "font_hint": cjk_font_hint(&fonts),
        },
        "examples": examples_list,
    });

    if let Some(obj) = payload.as_object_mut() {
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

fn validate_with_warnings(
    chart_type: &str,
    options: &Value,
    limits: &RenderLimits,
) -> Result<(Vec<ValidationIssue>, Vec<String>), String> {
    maps::init_builtin_maps();
    let issues = charts_rs::validate_chart_json_with_limits(chart_type, options, limits)
        .map_err(|e| e.to_string())?;
    let warnings = collect_font_warnings(options);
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
) -> Vec<ContentBlock> {
    match format {
        FormatType::Svg => {
            let mut blocks = vec![ContentBlock::text(
                String::from_utf8_lossy(data).to_string(),
            )];
            if !warnings.is_empty() {
                blocks.push(ContentBlock::text(
                    serde_json::to_string_pretty(&json!({
                        "chart_type": chart_type,
                        "warnings": warnings,
                    }))
                    .unwrap_or_default(),
                ));
            }
            blocks
        }
        _ => {
            let mut summary = format!(
                "Rendered the {chart_type} chart as {} ({} bytes).",
                format.mime(),
                data.len()
            );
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

async fn render_validated_options_with_warnings(
    chart_type: &'static str,
    mut options: Value,
    format: FormatType,
    scale_override: Option<f32>,
    limits: RenderLimits,
    extra_warnings: Vec<String>,
) -> Result<CallToolResult, ErrorData> {
    let body_scale = match extract_and_strip_scale(&mut options) {
        Ok(s) => s,
        Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
    };
    let scale = match scale_override {
        Some(s) => match validate_scale(s) {
            Ok(valid) => valid,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        },
        None => body_scale.unwrap_or(DEFAULT_MCP_SCALE),
    };

    let (issues, mut warnings) = match validate_with_warnings(chart_type, &options, &limits) {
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

    let cache = cache::render_cache();
    let (cache_key, json_for_render) = if cache.is_enabled() {
        let json_bytes = serde_json::to_vec(&options).unwrap_or_default();
        let key = cache::value_render_key(chart_type, &json_bytes, format, quality, scale);
        if let Some(cached) = cache.get(&key) {
            return Ok(CallToolResult::success(format_render_success_blocks(
                chart_type, format, &cached, &warnings,
            )));
        }
        (Some(key), String::from_utf8(json_bytes).ok())
    } else {
        (None, None)
    };

    let data = if matches!(format, FormatType::Svg)
        && cache_key.is_some()
        && json_for_render
            .as_ref()
            .is_some_and(|json_str| json_str.len() <= 16 * 1024)
    {
        let json_str = json_for_render.as_deref().unwrap_or_default();
        let svg = charts_rs::render_chart_from_json_with_limits(chart_type, json_str, &limits)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        match encode_svg_owned(svg, format, quality, scale, &limits) {
            Ok(bytes) => bytes,
            Err(err) => return Ok(CallToolResult::error(vec![ContentBlock::text(err.message)])),
        }
    } else {
        let rendered = tokio::task::spawn_blocking(move || {
            let svg = match json_for_render {
                Some(json_str) => {
                    charts_rs::render_chart_from_json_with_limits(chart_type, &json_str, &limits)
                }
                None => {
                    charts_rs::render_chart_from_value_with_limits(chart_type, &options, &limits)
                }
            }
            .map_err(|e| e.to_string())?;
            encode_svg_owned(svg, format, quality, scale, &limits).map_err(|e| e.message)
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

    if let Some(key) = cache_key {
        cache.insert(key, data.clone());
    }

    Ok(CallToolResult::success(format_render_success_blocks(
        chart_type, format, &data, &warnings,
    )))
}

async fn render_validated_options(
    chart_type: &'static str,
    options: Value,
    format: FormatType,
    scale_override: Option<f32>,
    limits: RenderLimits,
) -> Result<CallToolResult, ErrorData> {
    render_validated_options_with_warnings(
        chart_type,
        options,
        format,
        scale_override,
        limits,
        Vec::new(),
    )
    .await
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
        Resource::new("charts://llms.txt", "llms_txt")
            .with_title("Service LLM Guide (llms.txt)")
            .with_description(
                "Concise HTTP API, MCP usage, live capabilities, selection guide, minimal examples, and diagram/source specs (mirrors GET /llms.txt).",
            )
            .with_mime_type("text/markdown"),
        Resource::new("charts://llms-full.txt", "llms_full_txt")
            .with_title("Full Service & Chart Reference (llms-full.txt)")
            .with_description(
                "Complete Markdown manual with full JSON option tables for all 40 chart types and all curated examples (mirrors GET /llms-full.txt).",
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

fn read_resource_content(uri: &str) -> Result<(String, &'static str), ErrorData> {
    let epoch = cache::runtime_epoch();
    if let Some(static_uri) = static_resource_cache_key(uri)
        && let Some((cached_epoch, text, mime)) = static_resource_cache().read().get(static_uri)
        && *cached_epoch == epoch
    {
        return Ok((text.clone(), *mime));
    }

    let result = match uri {
        "charts://llms.txt" => Ok((llms::render_llms_txt(), "text/markdown; charset=utf-8")),
        "charts://llms-full.txt" => {
            Ok((llms::render_llms_full_txt(), "text/markdown; charset=utf-8"))
        }
        _ => {
            let value = read_resource_value(uri)?;
            let text = serde_json::to_string_pretty(&value).unwrap_or_default();
            Ok((text, "application/json"))
        }
    }?;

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

#[derive(Debug, Clone, Default)]
pub struct ChartServer;

#[tool_router]
impl ChartServer {
    #[tool(
        description = "List all 40 supported chart types (31 core charts + `multi` + 8 diagram languages: `mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`), 10 source-format transpilers, selection/variant guides, live themes, loaded fonts, registered GeoJSON maps, and RenderLimits.",
        annotations(
            title = "List chart types",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_chart_types(&self) -> Result<CallToolResult, ErrorData> {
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
        description = "Get the Draft 2020-12 JSON Schema (`essential` or `full`), runtime theme/font/map enums, and verified examples for any of the 40 chart types. Includes `diagram_capabilities` for diagram languages and all 24 canonical Mermaid examples (plus `diagram_type` filter) when `chart_type: \"mermaid\"`.",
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
        match validate_with_warnings(chart_type, &value, &limits) {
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
        description = "Pre-validate and render a chart from JSON options to an image (png, jpeg, webp) or SVG text. Raster formats default to `scale: 2` (range `1.0..=4.0`) and lossless RGBA PNG (`quality: 0`). Defaults `allow_links` to `false` across all 8 diagram types. Returns structured ValidationIssue errors if invalid, plus non-blocking CJK/font warnings.",
        annotations(
            title = "Render chart",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn render_chart(
        &self,
        Parameters(params): Parameters<RenderChartParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let chart_type = params.chart_type.as_str();
        let format: FormatType = params.format.into();
        let limits = must_new_render_limits();
        let mut options = params.options;
        if is_diagram_chart_type(chart_type) && !options.contains_key("allow_links") {
            options.insert("allow_links".to_string(), Value::Bool(false));
        }
        render_validated_options(
            chart_type,
            Value::Object(options),
            format,
            params.scale,
            limits,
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
        let font_warnings = collect_font_warnings(&Value::Object(font_obj));

        let validation = charts_rs::validate_diagram(lang, &params.source);
        let mut issues: Vec<Value> = validation
            .issues
            .iter()
            .filter_map(|issue| serde_json::to_value(issue).ok())
            .collect();
        let mut valid = validation.valid;
        if params.source.len() > limits.max_diagram_source {
            valid = false;
            issues.insert(
                0,
                json!({
                    "severity": "error",
                    "code": "limit_exceeded",
                    "line": Value::Null,
                    "message": format!(
                        "{} source ({} bytes) exceeds max_diagram_source ({})",
                        lang.as_str(),
                        params.source.len(),
                        limits.max_diagram_source
                    ),
                    "suggestion": format!(
                        "reduce source size to <= {} bytes or increase limits.maxDiagramSource",
                        limits.max_diagram_source
                    ),
                }),
            );
        }

        let payload = json!({
            "valid": valid,
            "language": lang.as_str(),
            "issue_count": issues.len(),
            "issues": issues,
            "warnings": font_warnings,
        });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(
        description = "Render diagram source text explicitly as one of the 8 pure-Rust diagram languages (`mermaid`, `dot`, `dbml`, `wavedrom`, `svgbob`, `plantuml`, `c4`, `d2`) to an image (png, jpeg, webp) or SVG text. Raster formats default to `scale: 2` (range `1.0..=4.0`) and `allow_links` defaults to `false` for safety.",
        annotations(
            title = "Render diagram",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn render_diagram(
        &self,
        Parameters(params): Parameters<RenderDiagramParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let lang: charts_rs::DiagramLanguage = params.language.into();
        let format: FormatType = params.format.into();
        let limits = must_new_render_limits();

        let val = charts_rs::validate_diagram(lang, &params.source);
        if !val.valid {
            let mut font_obj = Map::new();
            font_obj.insert("source".to_string(), Value::String(params.source.clone()));
            if let Some(font) = &params.font_family {
                font_obj.insert("font_family".to_string(), Value::String(font.clone()));
            }
            let payload = json!({
                "valid": false,
                "language": lang.as_str(),
                "issue_count": val.issues.len(),
                "issues": val.issues,
                "warnings": collect_font_warnings(&Value::Object(font_obj)),
            });
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            )]));
        }

        let extra_warnings: Vec<String> = val
            .issues
            .iter()
            .filter(|issue| issue.severity == charts_rs::DiagramSeverity::Warning)
            .map(|issue| match issue.line {
                Some(line) => format!("line {line}: {}", issue.message),
                None => issue.message.clone(),
            })
            .collect();

        let mut options = Map::new();
        options.insert("source".to_string(), Value::String(params.source));
        options.insert(
            "allow_links".to_string(),
            Value::Bool(params.allow_links.unwrap_or(false)),
        );
        if let Some(theme) = params.theme {
            options.insert("theme".to_string(), Value::String(theme));
        }
        if let Some(font) = params.font_family {
            options.insert("font_family".to_string(), Value::String(font));
        }
        if let Some(width) = params.width {
            options.insert("width".to_string(), json!(width));
        }
        if let Some(height) = params.height {
            options.insert("height".to_string(), json!(height));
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
        render_validated_options_with_warnings(
            lang.as_str(),
            Value::Object(options),
            format,
            params.scale,
            limits,
            extra_warnings,
        )
        .await
    }

    #[tool(
        description = "Deterministically transpile 10 structured engineering formats (`sql_ddl`, `markdown_outline`, `json`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `cargo_metadata`, `go_mod_graph`, `package_lock`) into Mermaid or Graphviz DOT source text, optionally rendering to PNG/JPEG/WebP/SVG (`render: true`).",
        annotations(
            title = "Convert structured source to diagram",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn convert_source(
        &self,
        Parameters(params): Parameters<ConvertSourceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let fmt: charts_rs::SourceFormat = params.source_format.into();
        let limits = must_new_render_limits();
        if params.input.len() > limits.max_json_bytes {
            return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "Input payload ({} bytes) exceeds max_json_bytes ({})",
                params.input.len(),
                limits.max_json_bytes
            ))]));
        }

        let input = params.input;
        let converted = tokio::task::spawn_blocking(move || charts_rs::convert_source(fmt, &input))
            .await
            .map_err(|err| {
                ErrorData::internal_error(format!("convert task failed: {err}"), None)
            })?;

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
        if let Some(theme) = params.theme {
            options.insert("theme".to_string(), Value::String(theme));
        }
        if let Some(font) = params.font_family {
            options.insert("font_family".to_string(), Value::String(font));
        }
        if let Some(title) = params.title_text {
            options.insert("title_text".to_string(), Value::String(title));
        }

        let mut res = render_validated_options(
            converted.language.as_str(),
            Value::Object(options),
            format,
            params.scale,
            limits,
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
        let (text, mime) =
            tokio::task::spawn_blocking(move || read_resource_content(uri_for_blocking.as_str()))
                .await
                .map_err(|err| {
                    ErrorData::internal_error(format!("read resource failed: {err}"), None)
                })??;
        Ok(
            ReadResourceResult::new(vec![ResourceContents::text(text, uri).with_mime_type(mime)])
                .into(),
        )
    }
}

/// 创建MCP服务(Streamable HTTP)，无状态且以json响应
pub fn new_service() -> StreamableHttpService<ChartServer, NeverSessionManager> {
    let mcp_config = must_new_mcp_config();
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(mcp_config.allowed_hosts);
    StreamableHttpService::new(
        || Ok(ChartServer),
        Arc::new(NeverSessionManager::default()),
        config,
    )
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
            !catalog_payload["selection_and_variant_guide"]
                .as_array()
                .unwrap()
                .is_empty()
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
            ChartType::WordCloud,
        ] {
            let schema = build_enriched_schema(new_type, SchemaLevel::Essential, None).unwrap();
            assert!(
                !schema["examples"].as_array().unwrap().is_empty(),
                "missing examples for {:?}",
                new_type
            );
            if is_diagram_chart_type(new_type.as_str()) {
                assert!(schema["diagram_capabilities"].is_object());
            }
        }
        let dot_schema =
            build_enriched_schema(ChartType::Dot, SchemaLevel::Essential, None).unwrap();
        assert_eq!(dot_schema["dot_capabilities"]["allow_links_default"], false);

        let bar_essential =
            build_enriched_schema(ChartType::Bar, SchemaLevel::Essential, None).unwrap();
        let bar_full = build_enriched_schema(ChartType::Bar, SchemaLevel::Full, None).unwrap();
        assert!(bar_essential["schema"].to_string().len() < bar_full["schema"].to_string().len());
        assert!(bar_essential["schema"]["properties"]["theme"]["enum"].is_array());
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
        let server = ChartServer;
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

        // render_chart returns structured issues on invalid input
        let err_res = server
            .render_chart(Parameters(RenderChartParams {
                chart_type: ChartType::Bar,
                options: bad_opts,
                format: ImageFormat::Svg,
                scale: None,
            }))
            .await
            .unwrap();
        assert_eq!(err_res.is_error, Some(true));
        let err_json: Value =
            serde_json::from_str(err_res.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert!(err_json["issues"].as_array().unwrap().len() >= 2);

        // render_chart defaults PNG raster scale to 2x and supports explicit scale=1
        let bar_opts = serde_json::from_str::<Map<String, Value>>(
            r#"{"width":80,"height":48,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[1,3]}]}"#,
        )
        .unwrap();
        let png_2x_res = server
            .render_chart(Parameters(RenderChartParams {
                chart_type: ChartType::Bar,
                options: bar_opts.clone(),
                format: ImageFormat::Png,
                scale: None,
            }))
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
            .render_chart(Parameters(RenderChartParams {
                chart_type: ChartType::Bar,
                options: bar_opts.clone(),
                format: ImageFormat::Png,
                scale: Some(1.0),
            }))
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
            .render_chart(Parameters(RenderChartParams {
                chart_type: ChartType::Bar,
                options: bar_opts,
                format: ImageFormat::Png,
                scale: Some(5.0),
            }))
            .await
            .unwrap();
        assert_eq!(invalid_scale_res.is_error, Some(true));

        // Unified diagram tool defaults allow_links to false across mermaid / dot / d2 / dbml
        let linked_src =
            "flowchart LR\n  A[Docs] --> B[End]\n  click A href \"https://example.com\"";
        let default_res = server
            .render_diagram(Parameters(RenderDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: linked_src.to_string(),
                theme: None,
                font_family: None,
                width: None,
                height: None,
                title_text: None,
                compact: None,
                sketch: None,
                allow_links: None,
                format: ImageFormat::Svg,
                scale: None,
            }))
            .await
            .unwrap();
        assert_ne!(default_res.is_error, Some(true));
        let default_svg = default_res.content[0].as_text().unwrap().text.as_str();
        assert!(!default_svg.contains("<a "));

        let mut raw_map = Map::new();
        raw_map.insert("source".to_string(), Value::String(linked_src.to_string()));
        let via_render_chart = server
            .render_chart(Parameters(RenderChartParams {
                chart_type: ChartType::Mermaid,
                options: raw_map,
                format: ImageFormat::Svg,
                scale: None,
            }))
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
            .render_diagram(Parameters(RenderDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: linked_src.to_string(),
                theme: None,
                font_family: None,
                width: None,
                height: None,
                title_text: None,
                compact: None,
                sketch: None,
                allow_links: Some(true),
                format: ImageFormat::Svg,
                scale: None,
            }))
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
                .render_diagram(Parameters(RenderDiagramParams {
                    language: lang,
                    source: src.to_string(),
                    theme: None,
                    font_family: None,
                    width: None,
                    height: None,
                    title_text: None,
                    compact: None,
                    sketch: None,
                    allow_links: None,
                    format: ImageFormat::Png,
                    scale: Some(2.0),
                }))
                .await
                .unwrap();
            assert_ne!(png_res.is_error, Some(true));
            assert!(!png_res.content[0].as_image().unwrap().data.is_empty());
        }

        // validate_diagram reports language_mismatch and unsupported diagrams clearly
        let bad_mermaid = server
            .validate_diagram(Parameters(ValidateDiagramParams {
                language: DiagramLanguageParam::Mermaid,
                source: "journey\n  title My working day".to_string(),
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
            .render_diagram(Parameters(RenderDiagramParams {
                language: DiagramLanguageParam::Dot,
                source: dot_linked_src.to_string(),
                theme: None,
                font_family: None,
                width: None,
                height: None,
                title_text: None,
                compact: None,
                sketch: None,
                allow_links: None,
                format: ImageFormat::Svg,
                scale: None,
            }))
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
            .render_diagram(Parameters(RenderDiagramParams {
                language: DiagramLanguageParam::Dot,
                source: dot_linked_src.to_string(),
                theme: None,
                font_family: None,
                width: None,
                height: None,
                title_text: None,
                compact: None,
                sketch: None,
                allow_links: Some(true),
                format: ImageFormat::Svg,
                scale: None,
            }))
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
            .convert_source(Parameters(ConvertSourceParams {
                source_format: SourceFormatParam::SqlDdl,
                input: sql.to_string(),
                render: None,
                theme: None,
                font_family: None,
                title_text: None,
                format: ImageFormat::Png,
                scale: None,
            }))
            .await
            .unwrap();
        assert_ne!(conv_only.is_error, Some(true));
        let conv_json: Value =
            serde_json::from_str(conv_only.content[0].as_text().unwrap().text.as_str()).unwrap();
        assert_eq!(conv_json["language"], "mermaid");
        assert!(conv_json["source"].as_str().unwrap().contains("erDiagram"));

        let conv_png = server
            .convert_source(Parameters(ConvertSourceParams {
                source_format: SourceFormatParam::SqlDdl,
                input: sql.to_string(),
                render: Some(true),
                theme: Some("ant".to_string()),
                font_family: None,
                title_text: None,
                format: ImageFormat::Png,
                scale: Some(2.0),
            }))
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
    }

    #[test]
    fn mcp_resources_cover_all_uris_and_return_not_found() {
        assert_eq!(static_resources().len(), 8);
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
            "charts://examples/word_cloud",
            "charts://examples/multi_chart",
            "charts://examples/mermaid/flowchart",
            "charts://examples/mermaid/graph",
            "charts://examples/mermaid/gitGraph",
            "charts://examples/mermaid/packet",
            "charts://examples/mermaid/C4Container",
        ] {
            let (body, mime) =
                read_resource_content(uri).unwrap_or_else(|e| panic!("{uri}: {e:?}"));
            assert_eq!(mime, "application/json");
            let val: Value = serde_json::from_str(&body).unwrap();
            assert!(val.is_object());
        }

        let empty_type = read_resource_content("charts://examples/");
        assert!(empty_type.is_err());
        let missing = read_resource_content("charts://examples/nonexistent");
        assert!(missing.is_err());
        let missing_diag = read_resource_content("charts://examples/mermaid/journey");
        assert!(missing_diag.is_err());
        let unknown = read_resource_content("charts://unknown");
        assert!(unknown.is_err());
    }
}
