use glob::glob;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use super::{TemplateKind, TemplateSpec};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BilingualText {
    pub en: String,
    pub zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PresetVariable {
    pub name: String,
    pub var_type: String,
    pub required: bool,
    pub description: BilingualText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

fn default_preset_source() -> String {
    "builtin".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReportPreset {
    pub id: String,
    pub name: String,
    pub description: BilingualText,
    pub kind: TemplateKind,
    #[serde(default)]
    pub variables: Vec<PresetVariable>,
    #[serde(default = "default_empty_obj")]
    pub sample_data: Value,
    pub template: TemplateSpec,
    #[serde(default = "default_preset_source")]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PresetSummary {
    pub id: String,
    pub name: String,
    pub description: BilingualText,
    pub kind: TemplateKind,
    pub variables: Vec<PresetVariable>,
    pub sample_data: Value,
    pub source: String,
}

impl From<&ReportPreset> for PresetSummary {
    fn from(p: &ReportPreset) -> Self {
        Self {
            id: p.id.clone(),
            name: p.name.clone(),
            description: p.description.clone(),
            kind: p.kind,
            variables: p.variables.clone(),
            sample_data: p.sample_data.clone(),
            source: p.source.clone(),
        }
    }
}

fn default_empty_obj() -> Value {
    Value::Object(Default::default())
}

#[derive(Debug, Clone)]
pub struct PresetCatalog {
    entries: BTreeMap<String, ReportPreset>,
}

impl PresetCatalog {
    pub fn with_builtins() -> Self {
        let mut entries = BTreeMap::new();
        for preset in builtin_presets() {
            entries.insert(preset.id.clone(), preset);
        }
        Self { entries }
    }

    pub fn list(&self) -> Vec<PresetSummary> {
        self.entries.values().map(PresetSummary::from).collect()
    }

    pub fn get(&self, id: &str) -> Option<ReportPreset> {
        self.entries.get(id.trim()).cloned()
    }

    pub fn insert(&mut self, preset: ReportPreset) {
        self.entries.insert(preset.id.clone(), preset);
    }

    pub fn load_from_dir(&mut self, dir: &str) -> usize {
        let dir = dir.trim();
        if dir.is_empty() {
            return 0;
        }
        let base = Path::new(dir);
        let patterns = [
            format!("{dir}/*.json"),
            format!("{dir}/*.md"),
            format!("{dir}/**/*.json"),
            format!("{dir}/**/*.md"),
        ];
        let mut files = BTreeSet::<PathBuf>::new();
        for pattern in patterns {
            if let Ok(entries) = glob(&pattern) {
                for entry in entries.flatten() {
                    if entry.is_file() {
                        files.insert(entry);
                    }
                }
            }
        }
        let mut loaded = 0usize;
        for file in files {
            match parse_custom_preset_file(base, &file) {
                Ok(preset) => {
                    self.insert(preset);
                    loaded += 1;
                }
                Err(err) => {
                    tracing::warn!(path = %file.display(), error = %err, "skip invalid custom preset");
                }
            }
        }
        loaded
    }
}

static CATALOG: OnceLock<RwLock<PresetCatalog>> = OnceLock::new();

fn global_catalog() -> &'static RwLock<PresetCatalog> {
    CATALOG.get_or_init(|| RwLock::new(PresetCatalog::with_builtins()))
}

pub fn load_presets_from_dirs(dirs: &str) {
    let mut loaded_total = 0usize;
    if let Ok(mut guard) = global_catalog().write() {
        for dir in dirs.split(',') {
            loaded_total += guard.load_from_dir(dir);
        }
    }
    if loaded_total > 0 {
        crate::cache::bump_runtime_epoch();
    }
}

pub fn list_presets() -> Vec<PresetSummary> {
    global_catalog()
        .read()
        .map(|guard| guard.list())
        .unwrap_or_default()
}

pub fn get_preset(name: &str) -> Option<ReportPreset> {
    global_catalog().read().ok()?.get(name)
}

fn stem_id_from_path(base: &Path, file: &Path) -> Option<String> {
    let rel = file.strip_prefix(base).unwrap_or(file);
    let stem = rel.with_extension("");
    let raw = stem.to_string_lossy().replace(['\\', '/'], "_");
    let trimmed = raw.trim_matches('_');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn is_valid_preset_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Deserialize)]
struct RawJsonPresetDescriptor {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<BilingualText>,
    #[serde(default)]
    kind: Option<TemplateKind>,
    #[serde(default)]
    variables: Vec<PresetVariable>,
    #[serde(default = "default_empty_obj")]
    sample_data: Value,
    template: Value,
}

#[derive(Deserialize, Default)]
struct RawMarkdownPresetHeader {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<BilingualText>,
    #[serde(default)]
    variables: Vec<PresetVariable>,
    #[serde(default = "default_empty_obj")]
    sample_data: Value,
}

pub(crate) fn parse_custom_preset_file(base: &Path, file: &Path) -> Result<ReportPreset, String> {
    let fallback_id = stem_id_from_path(base, file)
        .ok_or_else(|| "unable to derive preset id from filename".to_string())?;
    let ext = file
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let content = fs::read_to_string(file).map_err(|e| format!("read error: {e}"))?;

    match ext.as_str() {
        "json" => {
            let value: Value =
                serde_json::from_str(&content).map_err(|e| format!("invalid JSON: {e}"))?;
            if value.get("template").is_some() {
                let raw: RawJsonPresetDescriptor = serde_json::from_value(value)
                    .map_err(|e| format!("invalid preset descriptor: {e}"))?;
                let id = raw
                    .id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(fallback_id);
                if !is_valid_preset_id(&id) {
                    return Err(format!("invalid preset id `{id}`"));
                }
                let name = raw.name.unwrap_or_else(|| id.clone());
                let description = raw.description.unwrap_or_else(|| BilingualText {
                    en: format!("Custom preset `{id}`"),
                    zh: format!("自定义预设 `{id}`"),
                });
                let (kind, spec) = match (&raw.kind, raw.template) {
                    (Some(TemplateKind::Markdown), Value::String(s)) | (None, Value::String(s)) => {
                        (TemplateKind::Markdown, TemplateSpec::Markdown(s))
                    }
                    (Some(TemplateKind::ChartJson), tpl @ Value::Object(_))
                    | (None, tpl @ Value::Object(_)) => {
                        (TemplateKind::ChartJson, TemplateSpec::ChartJson(tpl))
                    }
                    _ => {
                        return Err(
                            "preset `template` must be a JSON object (chart_json) or string (markdown)"
                                .to_string(),
                        );
                    }
                };
                Ok(ReportPreset {
                    id,
                    name,
                    description,
                    kind,
                    variables: raw.variables,
                    sample_data: raw.sample_data,
                    template: spec,
                    source: "custom".to_string(),
                })
            } else if value.is_object() {
                if !is_valid_preset_id(&fallback_id) {
                    return Err(format!("invalid preset id `{fallback_id}`"));
                }
                Ok(ReportPreset {
                    id: fallback_id.clone(),
                    name: fallback_id.clone(),
                    description: BilingualText {
                        en: format!("Custom chart preset `{fallback_id}`"),
                        zh: format!("自定义图表预设 `{fallback_id}`"),
                    },
                    kind: TemplateKind::ChartJson,
                    variables: Vec::new(),
                    sample_data: default_empty_obj(),
                    template: TemplateSpec::ChartJson(value),
                    source: "custom".to_string(),
                })
            } else {
                Err("JSON preset must be a JSON object".to_string())
            }
        }
        "md" => {
            let (header, body) = if let Some(rest) = content.strip_prefix("---json\n") {
                if let Some((front, md_body)) = rest.split_once("\n---\n") {
                    let hdr: RawMarkdownPresetHeader = serde_json::from_str(front)
                        .map_err(|e| format!("invalid markdown JSON frontmatter: {e}"))?;
                    (hdr, md_body.to_string())
                } else {
                    (RawMarkdownPresetHeader::default(), content)
                }
            } else {
                (RawMarkdownPresetHeader::default(), content)
            };
            let id = header
                .id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback_id);
            if !is_valid_preset_id(&id) {
                return Err(format!("invalid preset id `{id}`"));
            }
            let name = header.name.unwrap_or_else(|| id.clone());
            let description = header.description.unwrap_or_else(|| BilingualText {
                en: format!("Custom markdown report preset `{id}`"),
                zh: format!("自定义 Markdown 报表预设 `{id}`"),
            });
            Ok(ReportPreset {
                id,
                name,
                description,
                kind: TemplateKind::Markdown,
                variables: header.variables,
                sample_data: header.sample_data,
                template: TemplateSpec::Markdown(body),
                source: "custom".to_string(),
            })
        }
        other => Err(format!("unsupported preset file extension `{other}`")),
    }
}

fn builtin_presets() -> Vec<ReportPreset> {
    vec![
        preset_weekly_kpi(),
        preset_daily_inspection(),
        preset_sql_insight(),
        preset_billing_statement(),
        preset_weekly_report(),
    ]
}

fn preset_weekly_kpi() -> ReportPreset {
    ReportPreset {
        id: "weekly_kpi".to_string(),
        name: "Weekly KPI Summary".to_string(),
        description: BilingualText {
            en: "Weekly KPI trend line chart combining business labels and multiple metric series."
                .to_string(),
            zh: "周度核心 KPI 趋势折线图预设，支持多系列业务指标与主题动态注入。".to_string(),
        },
        kind: TemplateKind::ChartJson,
        variables: vec![
            PresetVariable {
                name: "title".to_string(),
                var_type: "string".to_string(),
                required: true,
                description: BilingualText {
                    en: "Primary chart title".to_string(),
                    zh: "主标题文本".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "subtitle".to_string(),
                var_type: "string".to_string(),
                required: false,
                description: BilingualText {
                    en: "Optional reporting period subtitle".to_string(),
                    zh: "可选副标题（如周期范围）".to_string(),
                },
                default: Some(json!("Week-over-Week Performance")),
            },
            PresetVariable {
                name: "theme".to_string(),
                var_type: "string".to_string(),
                required: false,
                description: BilingualText {
                    en: "Theme name (e.g. ant, light, dark, vintage)".to_string(),
                    zh: "图表主题名称".to_string(),
                },
                default: Some(json!("ant")),
            },
            PresetVariable {
                name: "periods".to_string(),
                var_type: "array<string>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Ordered X-axis date or week buckets".to_string(),
                    zh: "X 轴时间周期标签数组".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "series".to_string(),
                var_type: "array<object>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Series objects with `name` and numeric `data` array".to_string(),
                    zh: "系列数据列表，每项包含 `name` 与数值数组 `data`".to_string(),
                },
                default: None,
            },
        ],
        sample_data: json!({
            "title": "Weekly Growth KPI",
            "subtitle": "2026-W18 (Mon - Sun)",
            "theme": "ant",
            "periods": ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
            "series": [
                { "name": "Active Users", "data": [1240, 1380, 1510, 1690, 1820, 1450, 1390] },
                { "name": "Paid Conversions", "data": [180, 210, 245, 290, 315, 220, 195] }
            ]
        }),
        template: TemplateSpec::ChartJson(json!({
            "type": "line",
            "width": 720,
            "height": 420,
            "theme": { "$var": "theme", "default": "ant" },
            "title_text": "{{title}}",
            "sub_title_text": { "$var": "subtitle", "default": "Week-over-Week Performance" },
            "legend_show": true,
            "x_axis_data": { "$var": "periods" },
            "series_list": { "$var": "series" }
        })),
        source: "builtin".to_string(),
    }
}

fn preset_daily_inspection() -> ReportPreset {
    ReportPreset {
        id: "daily_inspection".to_string(),
        name: "Daily Ops Inspection".to_string(),
        description: BilingualText {
            en: "Composite multi-chart dashboard pairing per-service latency bars with hourly error-rate trends."
                .to_string(),
            zh: "每日运维巡检双图看板预设，联动展示微服务 P99 耗时柱状图与小时级异常趋势。".to_string(),
        },
        kind: TemplateKind::ChartJson,
        variables: vec![
            PresetVariable {
                name: "report_date".to_string(),
                var_type: "string".to_string(),
                required: true,
                description: BilingualText {
                    en: "Inspection date label".to_string(),
                    zh: "巡检日期标识".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "services".to_string(),
                var_type: "array<string>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Service names on latency chart".to_string(),
                    zh: "巡检服务名称列表".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "latency_ms".to_string(),
                var_type: "array<number>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Per-service P99 latency values in ms".to_string(),
                    zh: "各服务 P99 延迟（毫秒）".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "timestamps".to_string(),
                var_type: "array<string>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Time buckets for error trend line".to_string(),
                    zh: "异常率折线时间点".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "error_series".to_string(),
                var_type: "array<object>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Error count/rate series list".to_string(),
                    zh: "异常趋势系列列表".to_string(),
                },
                default: None,
            },
        ],
        sample_data: json!({
            "report_date": "2026-05-01",
            "theme": "light",
            "services": ["gateway", "render-svg", "render-pdf", "short-link", "auth"],
            "latency_ms": [18, 42, 135, 11, 9],
            "timestamps": ["00:00", "04:00", "08:00", "12:00", "16:00", "20:00"],
            "error_series": [
                { "name": "5xx Errors", "data": [1, 0, 2, 4, 2, 1] },
                { "name": "429 Throttled", "data": [3, 1, 8, 19, 14, 6] }
            ]
        }),
        template: TemplateSpec::ChartJson(json!({
            "type": "multi",
            "margin": 12,
            "gap": 10,
            "child_charts": [
                {
                    "type": "bar",
                    "width": 680,
                    "height": 280,
                    "theme": { "$var": "theme", "default": "light" },
                    "title_text": "Daily Inspection ({{report_date}}) - P99 Latency (ms)",
                    "x_axis_data": { "$var": "services" },
                    "series_list": [
                        { "name": "P99 Latency (ms)", "data": { "$var": "latency_ms" } }
                    ]
                },
                {
                    "type": "line",
                    "width": 680,
                    "height": 260,
                    "theme": { "$var": "theme", "default": "light" },
                    "title_text": "Hourly Error & Throttle Trend ({{report_date}})",
                    "x_axis_data": { "$var": "timestamps" },
                    "series_list": { "$var": "error_series" }
                }
            ]
        })),
        source: "builtin".to_string(),
    }
}

fn preset_sql_insight() -> ReportPreset {
    ReportPreset {
        id: "sql_insight".to_string(),
        name: "SQL Query Insight".to_string(),
        description: BilingualText {
            en: "Bar breakdown visualizing aggregated SQL GROUP BY query outputs.".to_string(),
            zh: "SQL 聚合分析洞察预设，将 GROUP BY 查询结果直接绑定为分类对比柱状图。".to_string(),
        },
        kind: TemplateKind::ChartJson,
        variables: vec![
            PresetVariable {
                name: "query_name".to_string(),
                var_type: "string".to_string(),
                required: true,
                description: BilingualText {
                    en: "Query/metric title".to_string(),
                    zh: "查询分析标题".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "categories".to_string(),
                var_type: "array<string>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Grouped SQL dimension keys".to_string(),
                    zh: "SQL 分组维度名称数组".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "values".to_string(),
                var_type: "array<number>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Aggregated numeric values".to_string(),
                    zh: "聚合统计数值数组".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "metric_label".to_string(),
                var_type: "string".to_string(),
                required: false,
                description: BilingualText {
                    en: "Series legend label".to_string(),
                    zh: "指标图例名称".to_string(),
                },
                default: Some(json!("Rows / Revenue")),
            },
        ],
        sample_data: json!({
            "query_name": "Top Regions by Completed Orders",
            "summary": "SELECT region, SUM(revenue_k) FROM orders GROUP BY region",
            "metric_label": "Revenue ($k)",
            "categories": ["East China", "North America", "Europe", "Southeast Asia", "Japan"],
            "values": [412, 385, 294, 218, 176]
        }),
        template: TemplateSpec::ChartJson(json!({
            "type": "bar",
            "width": 680,
            "height": 400,
            "theme": { "$var": "theme", "default": "ant" },
            "title_text": "SQL Insight: {{query_name}}",
            "sub_title_text": { "$var": "summary", "default": "Aggregated SQL Result" },
            "x_axis_data": { "$var": "categories" },
            "series_list": [
                {
                    "name": { "$var": "metric_label", "default": "Value" },
                    "data": { "$var": "values" }
                }
            ]
        })),
        source: "builtin".to_string(),
    }
}

fn preset_billing_statement() -> ReportPreset {
    ReportPreset {
        id: "billing_statement".to_string(),
        name: "Billing Statement Table".to_string(),
        description: BilingualText {
            en: "Structured invoice and usage table preset for account billing statements."
                .to_string(),
            zh: "账单明细表格预设，用于按账户与计费周期导出规范对齐的资源用量账单表。".to_string(),
        },
        kind: TemplateKind::ChartJson,
        variables: vec![
            PresetVariable {
                name: "account_name".to_string(),
                var_type: "string".to_string(),
                required: true,
                description: BilingualText {
                    en: "Tenant or sponsor account name".to_string(),
                    zh: "账户或赞助者名称".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "billing_cycle".to_string(),
                var_type: "string".to_string(),
                required: false,
                description: BilingualText {
                    en: "Billing cycle string".to_string(),
                    zh: "计费周期描述".to_string(),
                },
                default: Some(json!("Current Billing Cycle")),
            },
            PresetVariable {
                name: "rows".to_string(),
                var_type: "array<array<string>>".to_string(),
                required: true,
                description: BilingualText {
                    en: "2D table rows including header row: [[col1, col2, col3], ...]".to_string(),
                    zh: "二维表格行数组（首行为表头）".to_string(),
                },
                default: None,
            },
        ],
        sample_data: json!({
            "account_name": "Acme Analytics",
            "billing_cycle": "2026-04-01 ~ 2026-04-30",
            "theme": "light",
            "rows": [
                ["Line Item", "Usage", "Amount"],
                ["HTTP SVG/PNG Render", "48,200 calls", "$19.28"],
                ["Vector PDF Export", "3,150 docs", "$12.60"],
                ["Signed URL CDN Direct", "120,000 hits", "$6.00"],
                ["Total Due", "171,350 ops", "$37.88"]
            ]
        }),
        template: TemplateSpec::ChartJson(json!({
            "type": "table",
            "width": 680,
            "theme": { "$var": "theme", "default": "light" },
            "title_text": "Billing Statement — {{account_name}}",
            "sub_title_text": { "$var": "billing_cycle", "default": "Current Billing Cycle" },
            "spans": [0.46, 0.27, 0.27],
            "text_aligns": ["left", "right", "right"],
            "header_font_weight": "bold",
            "data": { "$var": "rows" }
        })),
        source: "builtin".to_string(),
    }
}

fn preset_weekly_report() -> ReportPreset {
    ReportPreset {
        id: "weekly_report".to_string(),
        name: "Weekly Markdown Report".to_string(),
        description: BilingualText {
            en: "Multi-section Markdown report preset combining prose, KPI chart, table, and page break."
                .to_string(),
            zh: "周度图文 Markdown 报表预设，结合文字摘要、趋势图表、明细表格与分页符输出多页 PDF 或长图。".to_string(),
        },
        kind: TemplateKind::Markdown,
        variables: vec![
            PresetVariable {
                name: "title".to_string(),
                var_type: "string".to_string(),
                required: true,
                description: BilingualText {
                    en: "Report document title".to_string(),
                    zh: "报表标题".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "period".to_string(),
                var_type: "string".to_string(),
                required: true,
                description: BilingualText {
                    en: "Reporting period".to_string(),
                    zh: "统计周期".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "periods".to_string(),
                var_type: "array<string>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Chart X-axis labels".to_string(),
                    zh: "趋势图 X 轴标签".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "series".to_string(),
                var_type: "array<object>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Chart series list".to_string(),
                    zh: "趋势图系列数组".to_string(),
                },
                default: None,
            },
            PresetVariable {
                name: "rows".to_string(),
                var_type: "array<object>".to_string(),
                required: true,
                description: BilingualText {
                    en: "Breakdown rows with `name` and `value`".to_string(),
                    zh: "明细行对象数组（含 `name` 和 `value`）".to_string(),
                },
                default: None,
            },
        ],
        sample_data: json!({
            "title": "Weekly Service Health Report",
            "period": "2026-W18",
            "periods": ["Mon", "Tue", "Wed", "Thu", "Fri"],
            "series": [{ "name": "Requests (k)", "data": [42, 48, 53, 61, 58] }],
            "rows": [
                { "name": "Gateway", "value": "99.98%" },
                { "name": "Render PDF", "value": "99.95%" }
            ]
        }),
        template: TemplateSpec::Markdown(
            r#"# {{title}}

Reporting window: **{{period}}**.

> [!NOTE]
> Automated weekly summary generated from live telemetry.

```bar
{"width":480,"height":240,"x_axis_data":{{$json:periods}},"series_list":{{$json:series}}}
```

---

## Service Breakdown

| Service | Availability |
| --- | ---: |
{{#each rows}}
| {{name}} | {{value}} |
{{/each}}
"#
            .to_string(),
        ),
        source: "builtin".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::bind_chart_template;

    #[test]
    fn all_builtin_presets_bind_sample_data_and_render_svg_png_pdf() {
        let catalog = PresetCatalog::with_builtins();
        let limits = crate::config::must_new_render_limits();

        for id in [
            "weekly_kpi",
            "daily_inspection",
            "sql_insight",
            "billing_statement",
        ] {
            let preset = catalog.get(id).expect("builtin preset present");
            let TemplateSpec::ChartJson(tpl) = &preset.template else {
                panic!("expected ChartJson template for {id}");
            };
            let bound = bind_chart_template(tpl, &preset.sample_data).unwrap();
            let chart_type = bound["type"].as_str().unwrap();
            let issues =
                charts_rs::validate_chart_json_with_limits(chart_type, &bound, &limits).unwrap();
            assert!(
                issues.is_empty(),
                "preset `{id}` validation issues: {issues:?}"
            );

            let svg = charts_rs::render_chart_from_value_with_limits(chart_type, &bound, &limits)
                .unwrap();
            assert!(svg.starts_with("<svg"), "preset `{id}` svg invalid");

            let png = crate::controller::encode_svg_owned(
                svg.clone(),
                crate::controller::FormatType::Png,
                0,
                1.0,
                &limits,
            )
            .unwrap();
            assert!(png.starts_with(b"\x89PNG"), "preset `{id}` png invalid");

            let pdf = crate::controller::encode_svg_owned(
                svg,
                crate::controller::FormatType::Pdf,
                0,
                1.0,
                &limits,
            )
            .unwrap();
            assert!(pdf.starts_with(b"%PDF"), "preset `{id}` pdf invalid");
        }
    }

    #[test]
    fn custom_presets_load_json_and_markdown_from_temp_directory() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("charts_rs_web_presets_{nanos}"));
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            dir.join("custom_bar.json"),
            r#"{
                "id": "custom_bar",
                "name": "Custom Bar",
                "description": { "en": "Custom bar chart", "zh": "自定义柱状图" },
                "kind": "chart_json",
                "sample_data": { "label": "Alpha", "vals": [3, 7] },
                "template": {
                    "type": "bar",
                    "title_text": "Bar {{label}}",
                    "x_axis_data": ["A", "B"],
                    "series_list": [{ "name": "S", "data": { "$var": "vals" } }]
                }
            }"#,
        )
        .unwrap();

        fs::write(
            dir.join("raw_line.json"),
            r#"{
                "type": "line",
                "title_text": "Raw {{name}}",
                "x_axis_data": ["1", "2"],
                "series_list": [{ "name": "S", "data": [10, 20] }]
            }"#,
        )
        .unwrap();

        fs::write(
            dir.join("weekly_md.md"),
            "---json\n{\"id\":\"weekly_md\",\"name\":\"Weekly MD\",\"sample_data\":{\"title\":\"Hello\"}}\n---\n# {{title}}\n",
        )
        .unwrap();

        let mut catalog = PresetCatalog::with_builtins();
        let count = catalog.load_from_dir(dir.to_str().unwrap());
        assert_eq!(count, 3);

        let custom_bar = catalog.get("custom_bar").unwrap();
        assert_eq!(custom_bar.source, "custom");
        assert_eq!(custom_bar.kind, TemplateKind::ChartJson);

        let raw_line = catalog.get("raw_line").unwrap();
        assert_eq!(raw_line.kind, TemplateKind::ChartJson);

        let weekly_md = catalog.get("weekly_md").unwrap();
        assert_eq!(weekly_md.kind, TemplateKind::Markdown);
        assert_eq!(
            weekly_md.template,
            TemplateSpec::Markdown("# {{title}}\n".to_string())
        );

        let weekly_report = catalog.get("weekly_report").unwrap();
        assert_eq!(weekly_report.kind, TemplateKind::Markdown);
        let TemplateSpec::Markdown(md_tpl) = &weekly_report.template else {
            panic!("expected markdown template");
        };
        let bound_md =
            crate::template::bind_markdown_template(md_tpl, &weekly_report.sample_data).unwrap();
        let pdf_res = crate::report::render_markdown_report(
            &crate::report::ReportRenderRequest {
                markdown: &bound_md,
                title: Some("Weekly"),
                theme: Some("light"),
                font_family: None,
                format: crate::controller::FormatType::Pdf,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: None,
                footer_text: None,
            },
            &crate::config::must_new_render_limits(),
            &crate::normalize::NormalizeEnv::Runtime,
        )
        .unwrap();
        assert!(pdf_res.page_count >= 2);
        assert!(pdf_res.bytes.starts_with(b"%PDF-"));

        let _ = fs::remove_dir_all(&dir);
    }
}
