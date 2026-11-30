# HTTP & MCP API

[中文](./api-zh.md) · [Back to README](../README.md)

## HTTP Endpoints

| Method & Path | Description |
|---|---|
| `POST /api/charts/svg` | Render chart JSON options to SVG (`image/svg+xml`). |
| `POST /api/charts/png` | Render to PNG (`image/png`). Supports `?scale=<1..4>` (or JSON `"scale"`, query wins; default `1`) and JSON `"quality"` (`0`–`100`). |
| `POST /api/charts/jpeg` | Render to JPEG (`image/jpeg`). Supports `scale` and `quality` (`0` uses `92`). |
| `POST /api/charts/webp` | Render to lossless WebP (`image/webp`). Supports `scale`. |
| `POST /api/charts/avif` | Render to AVIF (`image/avif`, slowest encode). Supports `scale` and `quality` (`0` uses `90`). |
| `GET /api/charts?opts=<json>&format=<svg\|png\|jpeg\|webp\|avif>&scale=<1..4>` | GET preview endpoint (`format` defaults to `svg`, `scale` defaults to `1`). |
| `POST /api/charts/short-links?format=<...>&scale=<1..4>&ttl=<secs>` | Validate, trial-render SVG (plus scaled raster bounds check), and store a 10-char NanoID short link. Returns `{ id, path, url, format, scale, ttl, expires_at }`. |
| `GET /s/{id}?format=<...>&scale=<1..4>` | Render a stored short link (optional `format`/`scale` query overrides; returns `404` if missing or expired). |
| `GET /api/charts/short-links/{id}` | Retrieve stored metadata and raw `options` JSON (used by the Workbench `/?s={id}` reload flow; `expires_at` is `null` for SQL stores). |
| `GET /api/basic-info` | Return `families`, `themes`, `maps`, `chart_types`, and `charts-rs` `version`. |
| `GET /api/examples` | Return the unified Gallery catalog (94 verified examples: 70 chart variants + 22 Mermaid + 2 DOT). |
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

# Create a shareable short link
curl -sX POST 'http://127.0.0.1:5000/api/charts/short-links?format=png&scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"pie","rose_type":false,"series_list":[{"name":"Direct","data":[42]},{"name":"Search","data":[58]}]}'
```

## Rendering Parameters & Validation

Every chart payload is strictly validated before rendering: unknown keys (with typo hints), mismatched types, invalid enum values, or out-of-bounds dimensions return HTTP `400` JSON `{ "message", "category", "code", "status", "extra" }` instead of being silently ignored.

- **`type`** (34 supported types, defaults to `"bar"`): `bar`, `horizontal_bar`, `line`, `pie`, `radar`, `scatter`, `candlestick`, `table`, `heatmap`, `funnel`, `waterfall`, `calendar`, `gauge` (alias `guage`), `treemap`, `box_plot`, `sunburst`, `sankey`, `tree`, `graph`, `parallel`, `theme_river`, `histogram`, `polar_bar`, `chord`, `gantt`, `stat`, `timeline`, `word_cloud`, `map`, `lines`, `bullet`, `mermaid`, `dot`, `multi` (alias `multi_chart`).
- **`theme`**: `light`, `dark`, `ant`, `vintage`, `shine`, `walden`, `westeros`, `chalk`, `grafana`, `shadcn` (plus custom themes registered via `CHARTS_THEME_<name>`).
- **`scale`**: Raster pixel scale factor in `1.0`–`4.0` (ignored for SVG). HTTP API defaults to `1.0`; MCP & Web Workbench default to `2.0`. Scaled edges are bounded by `LIMITS_MAXCANVASSIDE`.
- **`quality`**: `0`–`100` (default `0`). For **PNG**, `0` keeps lossless 32-bit RGBA PNG while `1`–`100` applies NeuQuant palette quantization (64–256 colors, deflate 1–9). For **JPEG** / **AVIF**, `0` uses `92` / `90`. **WebP** is lossless.
- **`compact`**: Set `true` to strip whitespace, convert paths to relative coordinates, and merge grid lines (typically 20–30% smaller SVGs; raster endpoints compress SVG before rasterizing).
- **`sketch`**: Set `true` or `{"roughness", "seed", "font_family"}` to apply hand-drawn sketch styling to shapes, strokes, and charts.
- **`font_family`**: Defaults to `Roboto`. Unregistered font names fall back to `Roboto` for text measurement; for CJK text, specify a loaded CJK font such as `"Noto Sans SC"`.
- **`geo_json`**: Pass either a GeoJSON object or a registered map name (built-in `"demo"`, or loaded via `CHARTS_MAP_PATH`) for `map` and `lines`.
- **`texts`**: Overlay annotations, source captions, or watermarks (`reserve: true` allocates margin space).

For the full chart gallery (including Graphviz DOT) and complete per-field JSON option tables, inspect `GET /llms-full.txt` on a running instance or read upstream [`charts-rs/docs/gallery.md`](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) and [`charts-rs/docs/json.md`](https://github.com/vicanso/charts-rs/blob/main/docs/json.md).

## Mermaid Diagrams

`type: "mermaid"` renders **19 canonical diagram types** and **10 aliases** directly in Rust without Puppeteer or Chromium:

- **Canonical**: `flowchart`, `sequenceDiagram`, `stateDiagram-v2`, `classDiagram`, `erDiagram`, `mindmap`, `quadrantChart`, `pie`, `gantt`, `sankey-beta`, `xychart-beta`, `radar-beta`, `treemap-beta`, `timeline`, `packet-beta`, `kanban`, `gitGraph`, `block-beta`, `architecture-beta`
- **Aliases**: `graph` → `flowchart`, `stateDiagram` → `stateDiagram-v2`, `classDiagram-v2` → `classDiagram`, `sankey` → `sankey-beta`, `xychart` → `xychart-beta`, `radar` → `radar-beta`, `treemap` → `treemap-beta`, `packet` → `packet-beta`, `block` → `block-beta`, `architecture` → `architecture-beta`
- **Styling & Sketch**: Supports frontmatter `theme: base` + `themeVariables` (and JSON `"theme_variables"` overrides) as well as hand-drawn `look: handDrawn` / `handDrawnSeed` (or JSON `"sketch"`).
- **Link safety (`allow_links`)**: Defaults to `true` on HTTP API (allowing `http://`, `https://`, `mailto:`, and relative URLs while blocking `javascript:`/`data:`), and defaults to `false` in MCP `render_mermaid` / `render_chart("mermaid")`.

```json
{
  "type": "mermaid",
  "theme": "grafana",
  "source": "flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"
}
```

## Graphviz DOT Diagrams

`type: "dot"` renders directed (`digraph` via layered Sugiyama with `rankdir`, `rank=same`, nested `subgraph cluster_*`, `record`/`Mrecord`, HTML-like `<table>` `:port` cells, orthogonal/spline/polyline routing, and `constraint=false` cross edges) and undirected/force (`graph`, `layout=neato|fdp|circo`) DOT graphs purely in Rust:

- **Link safety (`allow_links`)**: Defaults to `false` on **both** HTTP API and MCP (`"allow_links": true` must be opted in explicitly to emit safe `http://`, `https://`, `mailto:`, or relative `<a href>` wrappers).
- **Size limits & styling**: Bounded by `LIMITS_MAXDOTSOURCE` (default `65536` bytes); supports `theme`, `font_family`, `title_*`, `texts`, `compact`, and `sketch`.

```json
{
  "type": "dot",
  "source": "digraph { rankdir=LR; Client -> Gateway -> Database; }"
}
```

## MCP Server (`/mcp`)

The stateless Streamable HTTP MCP endpoint (`/mcp`) lets AI assistants inspect live capabilities, validate options, and render charts, Mermaid diagrams, or Graphviz DOT diagrams:

- **Tools (8)**: `list_chart_types`, `get_chart_schema` (`essential` / `full`), `validate_chart`, `render_chart`, `validate_mermaid`, `render_mermaid`, `validate_dot`, `render_dot` (MCP raster output defaults to `png` at `scale: 2`).
- **Resources & Templates (8)**: `charts://themes`, `charts://fonts`, `charts://maps`, `charts://mermaid/capabilities`, `charts://llms.txt`, `charts://llms-full.txt`, `charts://examples/{type}`, `charts://examples/mermaid/{diagram}`.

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
