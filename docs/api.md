# HTTP & MCP API

[中文](./api-zh.md) · [Back to README](../README.md)

## HTTP Endpoints

| Method & Path | Description |
|---|---|
| `POST /api/charts/svg` | Render chart JSON options to SVG (`image/svg+xml`). |
| `POST /api/charts/pdf` | Render chart JSON options to vector PDF (`application/pdf`) with embedded subsetted fonts. Supports `?scale=<1..4>` (or JSON `"scale"`, query wins; default `1`). |
| `POST /api/charts/png` | Render to PNG (`image/png`). Supports `?scale=<1..4>` (or JSON `"scale"`, query wins; default `1`) and JSON `"quality"` (`0`–`100`). |
| `POST /api/charts/jpeg` | Render to JPEG (`image/jpeg`). Supports `scale` and `quality` (`0` uses `92`). |
| `POST /api/charts/webp` | Render to lossless WebP (`image/webp`). Supports `scale`. |
| `POST /api/charts/avif` | Render to AVIF (`image/avif`, slowest encode). Supports `scale` and `quality` (`0` uses `90`). |
| `GET /api/charts?opts=<json>&format=<svg\|pdf\|png\|jpeg\|webp\|avif>&scale=<1..4>&repair=<true\|false>` | GET preview endpoint (`format` defaults to `svg`, `scale` defaults to `1`; also supports Signed URLs via `pk`, `exp`, `sig`). |
| `POST /api/charts/validate` | Strictly validate chart/diagram JSON without auto-repairing; returns `{ valid, issues, warnings }`. |
| `POST /api/charts/signed-url?format=<...>&scale=<1..4>&ttl=<secs>&watermark_text=<text>` | Pro Key required; mints a stateless HMAC-signed unwatermarked (or custom `watermark_text`) `/api/charts?...&pk=...&exp=...&sig=...` URL. |
| `POST /api/charts/short-links?format=<...>&scale=<1..4>&ttl=<secs>&signed_read=<true\|false>&expose_meta=<true\|false>&watermark_text=<text>&short_link_id=<id>` | Normalize/repair, validate, trial-render, and store a 10-char NanoID short link (or fixed `short_link_id` with Pro Key; Free max `86400`s / 24h; Pro default `2592000`s / 30d, max `7776000`s / 90d). Returns `{ id, path, url, format, scale, ttl, expires_at, applied_fixes, watermarked, watermark_text?, expose_meta, signed_read, revision, is_fixed, updated? }`. |
| `PUT /api/charts/short-links/{id}?format=<...>&scale=<1..4>&ttl=<secs>&signed_read=<true\|false>&expose_meta=<true\|false>&watermark_text=<text>` | Pro Key required; idempotently creates or updates a fixed short link (`4..=64` ASCII `[A-Za-z0-9_-]`) owned by the same `owner_key_id`, incrementing `revision` to bust ETag immediately and serving `Cache-Control: public, max-age=60, must-revalidate` (`403` if owned by another key or anonymous). |
| `GET /s/{id}[.{ext}]?format=<...>&scale=<1..4>` | Render a stored short link; an optional extension (`.svg`, `.pdf`, `.png`, `.jpeg`, `.jpg`, `.webp`, `.avif`) overrides the output format, while unrecognized suffixes fall back to the stored format (`?format`/`?scale` overrides take precedence; requires `?exp=...&sig=...` when `signed_read=true`; returns `404` if missing or expired). |
| `GET /api/charts/short-links/{id}` | Retrieve stored metadata and raw `options` JSON (returns `404` if missing/expired, or `401`/`403` if `expose_meta=false` without matching Pro Key). |
| `POST /api/reports/render` | Deterministically render a multi-chart Markdown report (`application/json` or `text/markdown`) into multi-page A4 vector PDF (`X-Charts-Page-Count`), continuous tall PNG/SVG card, JPEG, WebP, or a short link (`output=short_link` / `short_link_id`), with optional `watermark_text` and `footer_text`. |
| `GET /api/presets` / `GET /api/presets/{name}` | List built-in (`weekly_kpi`, `daily_inspection`, `sql_insight`, `billing_statement`, `weekly_report`) and `CHARTS_PRESET_PATH` report presets with bilingual metadata, variable schemas, and `sample_data`. |
| `POST /api/templates/render` | Type-safely bind `data` (`{{path}}`, `{{$json:path}}`, `{{#each}}`) into a named `preset` or inline `template` (Chart JSON or Markdown) and return binary output or `output=short_link` / `short_link_id`, with optional `watermark_text` and (Markdown template) `footer_text`. |
| `GET /openapi.json` | Dynamically resolved OpenAPI 3.1.0 schema tailored for Dify, Coze, FastGPT, and GPT Actions (`BearerAuth` + resolved `servers[0].url`). |
| `POST /api/admin/pro-keys` | Issue, extend, revoke, or inspect Pro Keys (`Authorization: Bearer <PROKEY_ADMINTOKEN>`). |
| `POST /api/webhooks/sponsor` | Verify `X-Webhook-Signature` HMAC-SHA256 (`PROKEY_WEBHOOKSECRET`) for AfDian / LemonSqueezy / Polar.sh / generic sponsor webhook events and auto-issue/extend/revoke Pro Keys. |
| `GET /api/basic-info` | Return `families`, `themes`, `maps`, `chart_types`, `version`, `diagram_languages`, and `source_formats`. |
| `GET /api/examples` | Return the unified Gallery catalog (129 verified examples: 73 chart variants + 29 Mermaid + 17 Diagram DSLs + 10 source formats). |
| `GET /api/sources/formats` | List all 10 deterministic source-format transpilers with descriptions and minimal valid inputs. |
| `POST /api/sources/convert` | Transpile structured input (`sql_ddl`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `markdown_outline`, `json`, `cargo_metadata`, `go_mod_graph`, `package_lock`) to Mermaid or DOT; pass `?format=<slug>` for raw input bodies, or JSON `{"format", "input"}`. Add `render=<svg\|pdf\|png\|...>` to render directly. |
| `GET /api/fonts/default` | Serve embedded `Roboto` TTF font for browser SVG text consistency. |
| `GET /llms.txt` / `GET /llms-full.txt` | Auto-generated Markdown service & full JSON schema reference reflecting live runtime state. |
| `GET /ping` | Lightweight liveness check (`pong`). |
| `POST /mcp` | Stateless Streamable HTTP MCP endpoint. |

### Examples

```bash
# Render a 2x HiDPI PNG bar chart
curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.png

# Render a `go mod graph` dependency diagram directly via `/api/charts/svg`
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"go_mod_graph","title_text":"Go Modules","source":"example.com/app github.com/gin-gonic/gin@v1.10.0\ngithub.com/gin-gonic/gin@v1.10.0 golang.org/x/net@v0.34.0"}' \
  -o gomod.svg

# Create a shareable short link
curl -sX POST 'http://127.0.0.1:5000/api/charts/short-links?format=png&scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"pie","rose_type":false,"series_list":[{"name":"Direct","data":[42]},{"name":"Search","data":[58]}]}'
```

## Rendering Parameters, Ingress Normalization & Pro Tiers

HTTP render endpoints and `GET /api/charts` apply deterministic ingress normalization (`CHARTS_DEFAULTREPAIR=true` by default, overridable per request with `?repair=true|false`) and automatic CJK font fallback (`CHARTS_DEFAULTCJKFONT`, else `Noto Sans SC` or first non-`Roboto` loaded font when CJK text is present and `font_family` is omitted). Responses attach `X-Charts-Applied-Fixes` and `X-Charts-Auto-Font` headers whenever fixes or fallback fonts were applied. `POST /api/charts/validate` stays strictly non-repairing: unknown keys (with typo hints), mismatched types, invalid enum values, or out-of-bounds dimensions return HTTP `400` / `{ valid: false, issues, warnings }` rather than being silently ignored.

Pass an optional **Pro Key** via `Authorization: Bearer <key>`, `X-Pro-Key: <key>`, or `?key=<key>` across HTTP endpoints and `/mcp`: Free-tier requests include a subtle corner `vicanso` vector `<path>` badge (`WATERMARK_ENABLED=true`) and default rate/payload/TTL caps (`60` RPM, `1 MiB` JSON, `24h` short links); valid Pro Keys remove the watermark and unlock `600` RPM, `4 MiB` JSON, `30d` default / `90d` max short links, fixed short-link in-place upserts (`PUT /api/charts/short-links/{id}` / `short_link_id`), white-label `watermark_text` & report `footer_text` branding (up to 64 single-line chars; also unlocked without a key when `--no-watermark` / `WATERMARK_ENABLED=false`), and stateless Signed URLs (`POST /api/charts/signed-url`).

- **`type`** (41 supported types, defaults to `"bar"`, plus 10 source-format transpiler slugs): `bar`, `horizontal_bar`, `line`, `pie`, `radar`, `scatter`, `candlestick`, `table`, `heatmap`, `funnel`, `waterfall`, `calendar`, `gauge` (alias `guage`), `treemap`, `box_plot` (box / violin / ridgeline), `sunburst` (sunburst / icicle / flame graph), `sankey`, `tree`, `graph`, `parallel`, `theme_river`, `histogram`, `polar_bar`, `chord`, `gantt`, `stat`, `timeline`, `word_cloud`, `map`, `lines`, `bullet`, `venn`, `multi` (alias `multi_chart`), 8 diagram DSLs: `mermaid`, `dot` (`graphviz`), `c4` (`structurizr`), `d2`, `dbml`, `plantuml` (`puml`, `plant_uml`), `wavedrom` (`wave_drom`), `svgbob` (`bob`), and 10 source transpilers (`sql_ddl`, `markdown_outline`, `json`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `cargo_metadata`, `go_mod_graph`, `package_lock`, or `{"type":"source","format":"<slug>","source"|"input":...}`).
- **`axis_precision` / `value_precision`**: Optional integers (`0`–`20`) controlling fixed decimal places for `y_axis_configs` / `parallel` axis labels (`axis_precision`) and `gauge` series values (`value_precision`).
- **`theme`**: `light`, `dark`, `ant`, `vintage`, `shine`, `walden`, `westeros`, `chalk`, `grafana`, `shadcn` (plus custom themes registered via `CHARTS_THEME_<name>`), or an inline theme override object (`{ "extends"?: "<name>", ... }`).
- **`dark_theme`**: Optional built-in theme name or inline theme object; embeds `@media (prefers-color-scheme: dark)` rules for adaptive light/dark SVGs.
- **`scale`**: Raster pixel or PDF page scale factor in `1.0`–`4.0` (ignored for SVG). HTTP API and MCP `pdf` default to `1.0`; MCP & Web Workbench raster formats default to `2.0`. Scaled edges are bounded by `LIMITS_MAXCANVASSIDE` (and `14400` pt for PDF).
- **`quality`**: `0`–`100` (default `0`). For **PNG**, `0` keeps lossless 32-bit RGBA PNG while `1`–`100` uses `charts-rs`'s built-in 8-bit palette quantization (`16`–`256` colors with an exact-palette fast path, NeuQuant, and alpha `tRNS`). For **JPEG**, translucent pixels composite over white and `0` defaults to `92`; for **AVIF**, `0` defaults to `90` (speed `9`). **WebP** is lossless.
- **`compact`**: Set `true` to strip whitespace, convert paths to relative coordinates, and merge grid lines (typically 20–30% smaller SVGs; raster endpoints compress SVG before rasterizing).
- **`sketch`**: Set `true` or `{"roughness", "seed", "font_family"}` to apply hand-drawn sketch styling to shapes, strokes, and charts.
- **`animation`**: Set `true` or `{"duration_ms", "stagger_ms", "easing"}` to enable CSS entrance animations in SVG across all 41 chart types (32 core charts, `multi`, and 8 diagram DSLs).
- **`text_as_paths`**: Set `true` to outline SVG text into vector `<path>` glyphs so rendering does not depend on viewer fonts.
- **`tooltip_show`**: Set `true` to embed interactive SVG hover tooltips.
- **`font_family`**: Defaults to `Roboto`. Unregistered font names fall back to `Roboto` for text measurement; for CJK text, specify a loaded CJK font such as `"Noto Sans SC"`.
- **`geo_json`**: Pass either a GeoJSON object or a registered map name (built-in `"demo"`, or loaded via `CHARTS_MAP_PATH`) for `map` and `lines`.
- **`texts`**: Overlay annotations, source captions, or watermarks (`reserve: true` allocates margin space).

For the full chart gallery (including Graphviz DOT) and complete per-field JSON option tables, inspect `GET /llms-full.txt` on a running instance or read upstream [`charts-rs/docs/gallery.md`](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) and [`charts-rs/docs/json.md`](https://github.com/vicanso/charts-rs/blob/main/docs/json.md).

## Mermaid Diagrams

`type: "mermaid"` renders **26 canonical diagram types** and **10 aliases** directly in Rust without Puppeteer or Chromium:

- **Canonical**: `flowchart`, `sequenceDiagram`, `stateDiagram-v2`, `classDiagram`, `erDiagram`, `mindmap`, `quadrantChart`, `pie`, `gantt`, `sankey-beta`, `xychart-beta`, `radar-beta`, `treemap-beta`, `timeline`, `packet-beta`, `kanban`, `gitGraph`, `block-beta`, `architecture-beta`, `journey`, `requirementDiagram`, `C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment`
- **Aliases**: `graph` → `flowchart`, `stateDiagram` → `stateDiagram-v2`, `classDiagram-v2` → `classDiagram`, `sankey` → `sankey-beta`, `xychart` → `xychart-beta`, `radar` → `radar-beta`, `treemap` → `treemap-beta`, `packet` → `packet-beta`, `block` → `block-beta`, `architecture` → `architecture-beta`
- **Styling & Sketch**: Supports frontmatter `theme: base` + `themeVariables` (and JSON `"theme_variables"` overrides) as well as hand-drawn `look: handDrawn` / `handDrawnSeed` (or JSON `"sketch"`).
- **Link safety (`allow_links`)**: Defaults to `true` on HTTP API (allowing `http://`, `https://`, `mailto:`, and relative URLs while blocking `javascript:`/`data:`), and defaults to `false` in MCP `render_diagram` / `render_chart("mermaid")`.

```json
{
  "type": "mermaid",
  "theme": "grafana",
  "source": "flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"
}
```

## Pure-Rust Diagram Languages & Source Transpilers

In addition to `mermaid` and Graphviz `dot`, `charts-rs` natively renders 6 new diagram languages (all share `LIMITS_MAXDIAGRAMSOURCE` = `65536` default, and default `allow_links: false` in MCP):

- **`c4`** (Structurizr `workspace`, Mermaid `C4Context`/`C4Container`/`C4Component`/`C4Dynamic`/`C4Deployment`, and PlantUML C4 stdlib macros)
- **`d2`** (`direction`, containers, classes, `sql_table`, `class`, 21 shapes, crow's-foot arrowheads)
- **`dbml`** (`Table`, `Ref`, `Enum`, `TableGroup`, `Project`, `indexes`)
- **`plantuml`** (sequence, class/object, activity, state, component, `@startmindmap`, `@startwbs`, `@startgantt`)
- **`wavedrom`** (WaveJSON digital `signal` timing waveforms and `reg` bitfields)
- **`svgbob`** (ASCII & Unicode box-and-arrow diagrams)

10 deterministic source transpilers (`GET /api/sources/formats`, `POST /api/sources/convert`, MCP `convert_source`, and directly renderable via `/api/charts/*` or `/api/charts/short-links` using `"type": "<slug>"` or `{"type": "source", "format": "<slug>", "source"|"input": ...}`):
`sql_ddl` → Mermaid `erDiagram`; `markdown_outline` / `json` → Mermaid `mindmap`; `open_api` / `json_schema` / `graphql_sdl` / `protobuf` → Mermaid `classDiagram`; `cargo_metadata` / `go_mod_graph` / `package_lock` → Graphviz DOT `digraph`.

## MCP Server (`/mcp`)

The stateless Streamable HTTP MCP endpoint (`/mcp`) supports optional Pro Key authentication (`Authorization: Bearer <key>`, `X-Pro-Key: <key>`, or `/mcp?key=<key>` -> invalid/expired keys return HTTP `401`) and tiered rate limits, exposing 9 tools and 11 resources/templates:

- **Tools (9)**: `list_chart_types`, `get_chart_schema` (`essential` / `full`), `validate_chart` (strict), `render_chart` (inline or `output: "short_link"`), `validate_diagram` (strict), `render_diagram` (accepts theme names or inline `theme` / `dark_theme` objects, `text_as_paths`, `animation`, and `output: "short_link"`), `render_report` (Markdown report -> A4 vector PDF, tall PNG/SVG card, JPEG, WebP, or `output: "short_link"`), `render_template` (named preset or inline Chart JSON/Markdown template + `data` -> inline or `output: "short_link"`), `convert_source` (MCP raster output defaults to `png` at `scale: 2`, and also supports `jpeg`, `webp`, `svg`, and vector `pdf` returned as an `application/pdf` embedded blob resource at default `scale: 1`).
- **Resources & Templates (11)**: `charts://themes`, `charts://fonts`, `charts://maps`, `charts://diagrams`, `charts://sources`, `charts://mermaid/capabilities`, `charts://selection-guide`, `charts://llms.txt`, `charts://llms-full.txt`, `charts://examples/{type}`, `charts://examples/mermaid/{diagram}`.

Connect with Claude Code or `.mcp.json` (pass `Authorization: Bearer <Pro Key>` or `/mcp?key=<Pro Key>` for watermark-free renders and 90d short links):

```bash
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

```json
{
  "mcpServers": {
    "charts": {
      "type": "http",
      "url": "http://127.0.0.1:5000/mcp"
    }
  }
}
```

Host checking is disabled by default; set `MCP_ALLOWEDHOSTS` (comma-separated, e.g. `charts.example.com`) to reject unauthorized `Host` headers with HTTP `403`.
