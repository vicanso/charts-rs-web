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
| `GET /api/charts?opts=<json>&format=<svg\|pdf\|png\|jpeg\|webp\|avif>&scale=<1..4>` | GET preview endpoint (`format` defaults to `svg`, `scale` defaults to `1`). |
| `POST /api/charts/short-links?format=<...>&scale=<1..4>&ttl=<secs>` | Validate, trial-render SVG (plus scaled dimension bounds check), and store a 10-char NanoID short link. Returns `{ id, path, url, format, scale, ttl, expires_at }`. |
| `GET /s/{id}[.{ext}]?format=<...>&scale=<1..4>` | Render a stored short link; an optional extension (`.svg`, `.pdf`, `.png`, `.jpeg`, `.jpg`, `.webp`, `.avif`) overrides the output format, while unrecognized suffixes fall back to the stored format (`?format`/`?scale` query overrides take precedence; returns `404` if missing or expired). |
| `GET /api/charts/short-links/{id}` | Retrieve stored metadata and raw `options` JSON (used by the Workbench `/?s={id}` reload flow; `expires_at` is `null` for SQL stores). |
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

## Rendering Parameters & Validation

Every chart payload is strictly validated before rendering: unknown keys (with typo hints), mismatched types, invalid enum values, or out-of-bounds dimensions return HTTP `400` JSON `{ "message", "category", "code", "status", "extra" }` instead of being silently ignored.

- **`type`** (41 supported types, defaults to `"bar"`, plus 10 source-format transpiler slugs): `bar`, `horizontal_bar`, `line`, `pie`, `radar`, `scatter`, `candlestick`, `table`, `heatmap`, `funnel`, `waterfall`, `calendar`, `gauge` (alias `guage`), `treemap`, `box_plot` (box / violin / ridgeline), `sunburst` (sunburst / icicle / flame graph), `sankey`, `tree`, `graph`, `parallel`, `theme_river`, `histogram`, `polar_bar`, `chord`, `gantt`, `stat`, `timeline`, `word_cloud`, `map`, `lines`, `bullet`, `venn`, `multi` (alias `multi_chart`), 8 diagram DSLs: `mermaid`, `dot` (`graphviz`), `c4` (`structurizr`), `d2`, `dbml`, `plantuml` (`puml`, `plant_uml`), `wavedrom` (`wave_drom`), `svgbob` (`bob`), and 10 source transpilers (`sql_ddl`, `markdown_outline`, `json`, `open_api`, `json_schema`, `graphql_sdl`, `protobuf`, `cargo_metadata`, `go_mod_graph`, `package_lock`, or `{"type":"source","format":"<slug>","source"|"input":...}`).
- **`axis_precision` / `value_precision`**: Optional integers (`0`–`20`) controlling fixed decimal places for `y_axis_configs` / `parallel` axis labels (`axis_precision`) and `gauge` series values (`value_precision`).
- **`theme`**: `light`, `dark`, `ant`, `vintage`, `shine`, `walden`, `westeros`, `chalk`, `grafana`, `shadcn` (plus custom themes registered via `CHARTS_THEME_<name>`), or an inline theme override object (`{ "extends"?: "<name>", ... }`).
- **`dark_theme`**: Optional built-in theme name or inline theme object; embeds `@media (prefers-color-scheme: dark)` rules for adaptive light/dark SVGs.
- **`scale`**: Raster pixel or PDF page scale factor in `1.0`–`4.0` (ignored for SVG). HTTP API and MCP `pdf` default to `1.0`; MCP & Web Workbench raster formats default to `2.0`. Scaled edges are bounded by `LIMITS_MAXCANVASSIDE` (and `14400` pt for PDF).
- **`quality`**: `0`–`100` (default `0`). For **PNG**, `0` keeps lossless 32-bit RGBA PNG while `1`–`100` applies NeuQuant palette quantization (64–256 colors, deflate 1–9). For **JPEG** / **AVIF**, `0` uses `92` / `90`. **WebP** is lossless.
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

The stateless Streamable HTTP MCP endpoint (`/mcp`) lets AI assistants inspect live capabilities, validate options, transpile structured inputs, and render any of the 41 chart types / 8 diagram languages:

- **Tools (7)**: `list_chart_types`, `get_chart_schema` (`essential` / `full`), `validate_chart`, `render_chart`, `validate_diagram`, `render_diagram` (also accepts `dark_theme`, `text_as_paths`, and `animation`), `convert_source` (MCP raster output defaults to `png` at `scale: 2`, and also supports `jpeg`, `webp`, `svg`, and vector `pdf` returned as an `application/pdf` embedded blob resource at default `scale: 1`).
- **Resources & Templates (11)**: `charts://themes`, `charts://fonts`, `charts://maps`, `charts://diagrams`, `charts://sources`, `charts://mermaid/capabilities`, `charts://selection-guide`, `charts://llms.txt`, `charts://llms-full.txt`, `charts://examples/{type}`, `charts://examples/mermaid/{diagram}`.

Connect with Claude Code or `.mcp.json`:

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
