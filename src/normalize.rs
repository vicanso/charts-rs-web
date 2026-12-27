use std::collections::BTreeSet;
use std::sync::Arc;

use charts_rs::{AppliedFix, DiagramLanguage, RenderLimits};
use serde_json::{Map, Value};

use crate::config::{ChartsConfig, must_new_charts_config};

/// Dynamic or fixed normalization environment so unit and integration tests can
/// supply loaded fonts and config deterministically without mutating globals.
#[derive(Clone, Default)]
pub enum NormalizeEnv {
    #[default]
    Runtime,
    Scoped {
        config: ChartsConfig,
        chart_env: Arc<charts_rs::ChartEnv>,
    },
    #[cfg(test)]
    Fixed {
        config: ChartsConfig,
        loaded_fonts: Vec<String>,
    },
}

impl NormalizeEnv {
    #[allow(dead_code)]
    pub fn with_chart_env(config: ChartsConfig, chart_env: charts_rs::ChartEnv) -> Self {
        Self::Scoped {
            config,
            chart_env: Arc::new(chart_env),
        }
    }

    pub fn is_scoped(&self) -> bool {
        matches!(self, Self::Scoped { .. })
    }

    pub fn scope<R>(&self, f: impl FnOnce() -> R) -> R {
        match self {
            Self::Scoped { chart_env, .. } => chart_env.scope(f),
            _ => f(),
        }
    }

    pub fn config(&self) -> ChartsConfig {
        match self {
            Self::Runtime => must_new_charts_config(),
            Self::Scoped { config, .. } => config.clone(),
            #[cfg(test)]
            Self::Fixed { config, .. } => config.clone(),
        }
    }

    pub fn loaded_fonts(&self) -> Vec<String> {
        match self {
            Self::Runtime => loaded_fonts_ordered(),
            Self::Scoped { chart_env, .. } => chart_env.scope(loaded_fonts_ordered),
            #[cfg(test)]
            Self::Fixed { loaded_fonts, .. } => loaded_fonts.clone(),
        }
    }
}

/// Summary of ingress normalization applied to a chart or diagram input.
#[derive(Debug, Clone, Default)]
pub struct NormalizationReport {
    pub applied_fixes: Vec<AppliedFix>,
    pub auto_font: Option<String>,
}

impl NormalizationReport {
    pub fn applied_fix_count(&self) -> usize {
        self.applied_fixes.len()
    }
}

/// Returns `true` if `ch` belongs to a CJK Unified Ideograph, Hiragana, Katakana, or Hangul block.
pub fn is_cjk_char(ch: char) -> bool {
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

/// Returns `true` if `s` contains any CJK character.
pub fn str_contains_cjk(s: &str) -> bool {
    s.chars().any(is_cjk_char)
}

/// Returns `true` if any string anywhere inside `value` contains a CJK character.
pub fn value_contains_cjk(value: &Value) -> bool {
    match value {
        Value::String(s) => str_contains_cjk(s),
        Value::Array(arr) => arr.iter().any(value_contains_cjk),
        Value::Object(map) => map.values().any(value_contains_cjk),
        _ => false,
    }
}

/// Returns loaded font families with `charts_rs::DEFAULT_FONT_FAMILY` (`Roboto`) moved to index 0.
pub fn loaded_fonts_ordered() -> Vec<String> {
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

/// Resolve the default CJK font family from `preferred` (`CHARTS_DEFAULTCJKFONT`)
/// and `loaded_fonts`:
/// 1. `preferred` if non-empty and present in `loaded_fonts`;
/// 2. `"Noto Sans SC"` if present in `loaded_fonts`;
/// 3. first loaded family other than `Roboto`.
pub fn resolve_cjk_font(preferred: Option<&str>, loaded_fonts: &[String]) -> Option<String> {
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty())
        && let Some(found) = loaded_fonts
            .iter()
            .find(|f| *f == pref || f.eq_ignore_ascii_case(pref))
    {
        return Some(found.clone());
    }

    if let Some(noto) = loaded_fonts
        .iter()
        .find(|f| f.as_str() == "Noto Sans SC" || f.eq_ignore_ascii_case("Noto Sans SC"))
    {
        return Some(noto.clone());
    }

    loaded_fonts
        .iter()
        .find(|f| {
            let trimmed = f.trim();
            !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(charts_rs::DEFAULT_FONT_FAMILY)
        })
        .cloned()
}

fn non_empty_str_prop(obj: &Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn theme_font_family(obj: &Map<String, Value>) -> Option<String> {
    obj.get("theme")
        .and_then(|v| v.as_object())
        .and_then(|t| non_empty_str_prop(t, "font_family"))
}

fn has_explicit_font(obj: &Map<String, Value>) -> bool {
    non_empty_str_prop(obj, "font_family").is_some() || theme_font_family(obj).is_some()
}

fn collect_explicit_fonts(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    let Some(obj) = value.as_object() else {
        return;
    };
    if let Some(font) = non_empty_str_prop(obj, "font_family") {
        let p = if path.is_empty() {
            "font_family".to_string()
        } else {
            format!("{path}.font_family")
        };
        out.push((p, font));
    }
    if let Some(font) = theme_font_family(obj) {
        let p = if path.is_empty() {
            "theme.font_family".to_string()
        } else {
            format!("{path}.theme.font_family")
        };
        out.push((p, font));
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

fn has_non_default_cjk_risk(value: &Value, loaded: &[String]) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if let Some(children) = obj.get("child_charts").and_then(|v| v.as_array()) {
        let root_theme_has_non_default = theme_font_family(obj)
            .is_some_and(|f| !f.eq_ignore_ascii_case(charts_rs::DEFAULT_FONT_FAMILY));
        return children.iter().any(|child| {
            let inherits_root_theme = root_theme_has_non_default
                && child.as_object().is_some_and(|c| !c.contains_key("theme"));
            !inherits_root_theme && has_non_default_cjk_risk(child, loaded)
        });
    }
    if !value_contains_cjk(value) {
        return false;
    }
    let font = non_empty_str_prop(obj, "font_family").or_else(|| theme_font_family(obj));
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

/// Collect non-blocking warnings about unknown `font_family` names or CJK text
/// missing a non-default font, evaluated against `loaded`.
pub fn collect_font_warnings_with_fonts(value: &Value, loaded: &[String]) -> Vec<String> {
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

    if has_non_default_cjk_risk(value, loaded) {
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

/// Convenience wrapper for [`collect_font_warnings_with_fonts`] using current server fonts.
#[cfg(test)]
pub fn collect_font_warnings(value: &Value) -> Vec<String> {
    let loaded = loaded_fonts_ordered();
    collect_font_warnings_with_fonts(value, &loaded)
}

/// Inject `resolved_font` into a chart JSON value (or each eligible `child_charts`
/// entry for `multi`) when CJK characters are present and no explicit font is set.
pub fn inject_cjk_font(chart_type: &str, value: &mut Value, resolved_font: &str) -> Option<String> {
    let obj = value.as_object_mut()?;
    if chart_type == "multi" {
        let root_theme_has_font = theme_font_family(obj).is_some();
        let mut injected = false;
        if let Some(children) = obj.get_mut("child_charts").and_then(|v| v.as_array_mut()) {
            for child in children.iter_mut() {
                let has_cjk = value_contains_cjk(child);
                if !has_cjk {
                    continue;
                }
                if let Some(child_obj) = child.as_object_mut() {
                    let inherits_root_theme =
                        root_theme_has_font && !child_obj.contains_key("theme");
                    if !has_explicit_font(child_obj) && !inherits_root_theme {
                        child_obj.insert(
                            "font_family".to_string(),
                            Value::String(resolved_font.to_string()),
                        );
                        injected = true;
                    }
                }
            }
        }
        return injected.then(|| resolved_font.to_string());
    }

    if !has_explicit_font(obj) && obj.values().any(value_contains_cjk) {
        obj.insert(
            "font_family".to_string(),
            Value::String(resolved_font.to_string()),
        );
        return Some(resolved_font.to_string());
    }
    None
}

/// Apply deterministic repair (if `repair` is true) and CJK default font auto-selection
/// to a chart JSON value using explicit `preferred_cjk_font` and `loaded_fonts`.
pub fn normalize_chart_value_with(
    chart_type: &str,
    value: &mut Value,
    limits: &RenderLimits,
    repair: bool,
    preferred_cjk_font: Option<&str>,
    loaded_fonts: &[String],
) -> Result<NormalizationReport, charts_rs::Error> {
    let applied_fixes = if repair {
        let outcome = charts_rs::repair_chart_json_with_limits(chart_type, value, limits)?;
        *value = outcome.value;
        outcome.applied_fixes
    } else {
        Vec::new()
    };

    let auto_font = resolve_cjk_font(preferred_cjk_font, loaded_fonts)
        .and_then(|font| inject_cjk_font(chart_type, value, &font));

    Ok(NormalizationReport {
        applied_fixes,
        auto_font,
    })
}

/// Apply ingress normalization to a chart JSON value using `env` and optional `repair_override`.
pub fn normalize_chart_value_env(
    chart_type: &str,
    value: &mut Value,
    limits: &RenderLimits,
    repair_override: Option<bool>,
    env: &NormalizeEnv,
) -> Result<NormalizationReport, charts_rs::Error> {
    let cfg = env.config();
    let loaded = env.loaded_fonts();
    let repair = repair_override.unwrap_or(cfg.default_repair);
    normalize_chart_value_with(
        chart_type,
        value,
        limits,
        repair,
        Some(cfg.default_cjk_font.as_str()),
        &loaded,
    )
}

/// Apply deterministic diagram repair (if `repair` is true) and CJK default font
/// auto-selection to a diagram source + options map using explicit fonts/config.
pub fn normalize_diagram_input_with(
    language: DiagramLanguage,
    source: &str,
    options: &mut Map<String, Value>,
    limits: &RenderLimits,
    repair: bool,
    preferred_cjk_font: Option<&str>,
    loaded_fonts: &[String],
) -> (String, NormalizationReport, Vec<charts_rs::DiagramIssue>) {
    let (repaired_source, applied_fixes, remaining) = if repair {
        let outcome = charts_rs::repair_diagram_with_limits(language, source, limits);
        (outcome.source, outcome.applied_fixes, outcome.remaining)
    } else {
        let validation = charts_rs::validate_diagram_with_limits(language, source, limits);
        (source.to_string(), Vec::new(), validation.issues)
    };

    let has_cjk = str_contains_cjk(&repaired_source) || options.values().any(value_contains_cjk);
    let auto_font = if has_cjk && !has_explicit_font(options) {
        resolve_cjk_font(preferred_cjk_font, loaded_fonts).inspect(|font| {
            options.insert("font_family".to_string(), Value::String(font.clone()));
        })
    } else {
        None
    };

    (
        repaired_source,
        NormalizationReport {
            applied_fixes,
            auto_font,
        },
        remaining,
    )
}

/// Apply ingress normalization to diagram source + options using `env` and optional `repair_override`.
pub fn normalize_diagram_input_env(
    language: DiagramLanguage,
    source: &str,
    options: &mut Map<String, Value>,
    limits: &RenderLimits,
    repair_override: Option<bool>,
    env: &NormalizeEnv,
) -> (String, NormalizationReport, Vec<charts_rs::DiagramIssue>) {
    let cfg = env.config();
    let loaded = env.loaded_fonts();
    let repair = repair_override.unwrap_or(cfg.default_repair);
    normalize_diagram_input_with(
        language,
        source,
        options,
        limits,
        repair,
        Some(cfg.default_cjk_font.as_str()),
        &loaded,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolve_cjk_font_follows_priority_chain() {
        let fonts = vec![
            "Roboto".to_string(),
            "Alibaba PuHuiTi".to_string(),
            "Noto Sans SC".to_string(),
        ];

        assert_eq!(
            resolve_cjk_font(Some("Alibaba PuHuiTi"), &fonts).as_deref(),
            Some("Alibaba PuHuiTi")
        );
        assert_eq!(
            resolve_cjk_font(Some("alibaba puhuiti"), &fonts).as_deref(),
            Some("Alibaba PuHuiTi")
        );
        // Unloaded override falls back to Noto Sans SC when available.
        assert_eq!(
            resolve_cjk_font(Some("MissingFont"), &fonts).as_deref(),
            Some("Noto Sans SC")
        );
        assert_eq!(
            resolve_cjk_font(None, &fonts).as_deref(),
            Some("Noto Sans SC")
        );

        // Without Noto Sans SC, picks first non-Roboto loaded family.
        let custom_only = vec!["Roboto".to_string(), "Source Han Sans SC".to_string()];
        assert_eq!(
            resolve_cjk_font(None, &custom_only).as_deref(),
            Some("Source Han Sans SC")
        );

        // Only Roboto loaded -> None.
        let roboto_only = vec!["Roboto".to_string()];
        assert_eq!(resolve_cjk_font(None, &roboto_only), None);
    }

    #[test]
    fn normalize_chart_value_repairs_and_injects_cjk_font_deterministically() {
        let limits = RenderLimits::default();
        let fonts = vec!["Roboto".to_string(), "Noto Sans SC".to_string()];

        // 1. Numeric string + theme casing repair + CJK auto-font on root
        let mut bar = json!({
            "type": "bar",
            "width": "120",
            "theme": "Dark",
            "title_text": "月度销售",
            "x_axis_data": ["一月", "二月"],
            "series_list": [{"name": "收入", "data": ["120", "240"]}]
        });
        let report =
            normalize_chart_value_with("bar", &mut bar, &limits, true, None, &fonts).unwrap();
        assert_eq!(report.applied_fix_count(), 4);
        assert_eq!(report.auto_font.as_deref(), Some("Noto Sans SC"));
        assert_eq!(bar["width"], 120);
        assert_eq!(bar["theme"], "dark");
        assert_eq!(bar["series_list"][0]["data"][0], 120);
        assert_eq!(bar["font_family"], "Noto Sans SC");

        // 2. Explicit font_family or theme.font_family is preserved
        let mut explicit = json!({
            "title_text": "中文标题",
            "font_family": "CustomFont",
            "x_axis_data": ["甲"],
            "series_list": [{"name": "S", "data": [1]}]
        });
        let report2 =
            normalize_chart_value_with("bar", &mut explicit, &limits, true, None, &fonts).unwrap();
        assert_eq!(report2.auto_font, None);
        assert_eq!(explicit["font_family"], "CustomFont");

        let mut theme_font = json!({
            "title_text": "日本語テスト",
            "theme": {"extends": "light", "font_family": "Noto Serif JP"},
            "x_axis_data": ["A"],
            "series_list": [{"name": "S", "data": [1]}]
        });
        let report3 =
            normalize_chart_value_with("bar", &mut theme_font, &limits, true, None, &fonts)
                .unwrap();
        assert_eq!(report3.auto_font, None);
        assert!(theme_font.get("font_family").is_none());

        // 3. Non-CJK chart gets no font_family injection
        let mut ascii = json!({
            "title_text": "Monthly Sales",
            "x_axis_data": ["Jan", "Feb"],
            "series_list": [{"name": "Rev", "data": [10, 20]}]
        });
        let report4 =
            normalize_chart_value_with("bar", &mut ascii, &limits, true, None, &fonts).unwrap();
        assert_eq!(report4.auto_font, None);
        assert!(ascii.get("font_family").is_none());

        // 4. Multi chart injects only on CJK child_charts omitting font_family, never root
        let mut multi = json!({
            "type": "multi",
            "child_charts": [
                {
                    "type": "Bar",
                    "width": "240",
                    "title_text": "中文子图",
                    "x_axis_data": ["甲"],
                    "series_list": [{"name": "S", "data": ["10"]}]
                },
                {
                    "type": "line",
                    "title_text": "English Child",
                    "x_axis_data": ["A"],
                    "series_list": [{"name": "L", "data": [5]}]
                },
                {
                    "type": "pie",
                    "font_family": "ExplicitCJK",
                    "series_list": [{"name": "한국어", "data": [50]}]
                }
            ]
        });
        let multi_report =
            normalize_chart_value_with("multi", &mut multi, &limits, true, None, &fonts).unwrap();
        assert!(multi.get("font_family").is_none());
        assert_eq!(multi_report.auto_font.as_deref(), Some("Noto Sans SC"));
        assert!(multi_report.applied_fix_count() >= 3);
        assert_eq!(multi["child_charts"][0]["type"], "bar");
        assert_eq!(multi["child_charts"][0]["width"], 240);
        assert_eq!(multi["child_charts"][0]["font_family"], "Noto Sans SC");
        assert!(multi["child_charts"][1].get("font_family").is_none());
        assert_eq!(multi["child_charts"][2]["font_family"], "ExplicitCJK");
    }

    #[test]
    fn normalize_diagram_input_repairs_fence_and_injects_cjk_font() {
        let limits = RenderLimits::default();
        let fonts = vec!["Roboto".to_string(), "Noto Sans SC".to_string()];
        let mut opts = Map::new();

        let (repaired, report, issues) = normalize_diagram_input_with(
            DiagramLanguage::Mermaid,
            "```mermaid\nflowchart LR\n  开始 --> 结束\n```",
            &mut opts,
            &limits,
            true,
            None,
            &fonts,
        );
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(repaired, "flowchart LR\n  开始 --> 结束");
        assert_eq!(report.applied_fix_count(), 1);
        assert_eq!(report.applied_fixes[0].code, "strip_markdown_fence");
        assert_eq!(report.auto_font.as_deref(), Some("Noto Sans SC"));
        assert_eq!(
            opts.get("font_family").and_then(|v| v.as_str()),
            Some("Noto Sans SC")
        );

        let mut no_repair_opts = Map::new();
        let (_src, no_repair_report, no_repair_issues) = normalize_diagram_input_with(
            DiagramLanguage::Mermaid,
            "```mermaid\nflowchart LR\n  A --> B\n```",
            &mut no_repair_opts,
            &limits,
            false,
            None,
            &fonts,
        );
        assert_eq!(no_repair_report.applied_fix_count(), 0);
        assert!(!no_repair_issues.is_empty());
        assert!(no_repair_opts.is_empty());
    }
}
