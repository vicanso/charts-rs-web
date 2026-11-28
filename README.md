# charts-rs-web

[中文](./README-zh.md) · [Online Playground](https://charts.vicanso.dev/) · [charts-rs](https://github.com/vicanso/charts-rs)

**Pure-Rust chart & Mermaid rendering server, Web Workbench, and MCP Server** powered by [`charts-rs`](https://github.com/vicanso/charts-rs). Renders **30 chart types** (28 core charts + `multi` composite canvas + `mermaid`) and **13 Mermaid diagram types** directly to **SVG, PNG, JPEG, WebP, or AVIF** — with zero headless browser or Node.js runtime dependencies.

[![Apache licensed](https://img.shields.io/badge/license-apache2-blue.svg)](./LICENSE)
[![Docker Image](https://img.shields.io/docker/pulls/vicanso/charts-rs-web.svg)](https://hub.docker.com/r/vicanso/charts-rs-web)
[![Build & Publish](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml/badge.svg?branch=main)](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml)

<p align="center">
  <img src="./images/charts-demo.png" alt="charts-rs-web gallery showcasing charts and Mermaid diagrams">
</p>

<p align="center">
  <img src="./images/workbench-mermaid.png" alt="charts-rs-web workbench editing and previewing a Mermaid diagram">
</p>

## Highlights

- **Zero browser runtime**: Pure-Rust SVG generation and raster encoding (`SVG`, `PNG`, `JPEG`, `WebP`, `AVIF`) with HiDPI `scale` (`1`–`4`) and quality controls.
- **30 chart types + 13 Mermaid diagrams**: From bars, lines, pies, scatter/bubble, candlesticks, heatmaps, radar, and bullet charts to Sankey, chord, treemap, sunburst, Gantt, GeoJSON maps, inline-sparkline tables, `MultiChart` composites, and 13 canonical Mermaid diagram engines.
- **Interactive Web Workbench & Gallery**: Embedded React + Monaco workspace with 74 curated examples (60 chart variants + 14 Mermaid diagrams), dual `Mermaid` / `JSON` editor mode, Simple/Full option toggle, compact SVG toggle, light/dark UI sync, and one-click short-link sharing (`/s/{id}` and `/?s={id}`).
- **Stateless MCP Server (`/mcp`) & LLM Docs (`/llms.txt`, `/llms-full.txt`)**: Streamable HTTP MCP exposing 6 tools and 8 `charts://` resources/templates with Draft 2020-12 JSON Schemas (`essential` / `full`), multi-issue pre-validation (up to 50 structured `ValidationIssue` entries per pass), and CJK font hints.
- **Pluggable Short-Link Storage**: Bounded in-memory TTL store by default, or switch to **Redis** (standalone, `rediss://` TLS, Cluster) with TTL, or **PostgreSQL / MySQL** via pure-Rust **SQLx** for permanent link storage.

## Quick Start

Run with Docker (bundles `Noto Sans SC` CJK fonts and prebuilt web assets):

```bash
docker run -d --restart=always \
  -p 5000:5000 \
  --name charts-rs-web \
  vicanso/charts-rs-web
```

Open `http://127.0.0.1:5000` for the Web Workbench & Gallery, or call the HTTP API directly:

```bash
# Render a 2x HiDPI PNG bar chart
curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.png

# Render a Mermaid flowchart to SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"}' \
  -o flow.svg

# Create a shareable short link
curl -sX POST 'http://127.0.0.1:5000/api/charts/short-links?format=png&scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"pie","rose_type":false,"series_list":[{"name":"Direct","data":[42]},{"name":"Search","data":[58]}]}'
```

## HTTP API

### Rendering & Metadata Endpoints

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
| `GET /api/examples` | Return the unified Gallery catalog (60 chart variants + 14 Mermaid examples). |
| `GET /api/fonts/default` | Serve embedded `Roboto` TTF font for browser SVG text consistency. |
| `GET /llms.txt` / `GET /llms-full.txt` | Auto-generated Markdown service & full JSON schema reference reflecting live runtime state. |
| `GET /ping` | Lightweight liveness check (`pong`). |
| `POST /mcp` | Stateless Streamable HTTP MCP endpoint. |

### Common Options & Validation

Every chart payload is strictly validated before rendering: unknown keys (with typo hints), mismatched types, invalid enum values, or out-of-bounds dimensions return HTTP `400` JSON `{ "message", "category", "code", "status", "extra" }` instead of being silently ignored.

- `type`: Chart type (defaults to `"bar"` when omitted/empty; aliases `"multi_chart"` → `"multi"` and `"guage"` → `"gauge"` are accepted).
- `theme`: Built-in themes: `light`, `dark`, `ant`, `vintage`, `shine`, `walden`, `westeros`, `chalk`, `grafana`, `shadcn` (plus any custom theme registered via `CHARTS_THEME_<name>`).
- `scale`: Raster pixel scale factor in `1.0`–`4.0` (ignored for SVG). HTTP API defaults to `1.0`; MCP & Web Workbench default to `2.0`. Scaled pixel edges are bounded by `LIMITS_MAXCANVASSIDE`.
- `quality`: `0`–`100` (default `0`). For **PNG**, `0` keeps lossless 32-bit RGBA PNG while `1`–`100` applies NeuQuant palette quantization (64–256 colors, deflate 1–9). For **JPEG** / **AVIF**, `0` uses `92` / `90`. **WebP** is lossless.
- `compact`: Set `true` to strip whitespace, convert paths to relative coordinates, and merge grid lines (typically 20–30% smaller SVGs; raster endpoints compress SVG before rasterizing).
- `font_family`: Defaults to `Roboto`. Unregistered font names fall back to `Roboto` for text measurement; for CJK text, pass a loaded CJK font such as `"Noto Sans SC"`.
- `texts`: Overlay annotations, captions, or watermarks (`reserve: true` allocates margin space).
- `geo_json`: Pass either a GeoJSON object or a pre-registered map name (built-in `"demo"`, or loaded from `CHARTS_MAP_PATH`) for `map` and `lines`.

For the exhaustive per-field JSON reference across all 30 chart types, inspect `GET /llms-full.txt` on a running instance or see [`charts-rs/docs/json.md`](https://github.com/vicanso/charts-rs/blob/main/docs/json.md).

## Supported Chart Types & Mermaid

### All 30 Chart `type` Values

| `type` | Description & Key Variants |
|---|---|
| `bar` | Vertical bars (default), grouped, stacked (`stack`), 100% stacked (`stack_percent`), bar+line mix (`category: "line"`), `error_bar` |
| `horizontal_bar` | Horizontal ranking bars (`series_label_position`) |
| `line` | Line & area (`series_fill`), smooth, step (`step`), confidence band (`band`), numeric/time x-axis (`x_axis_values`), `mark_points` |
| `pie` | Nightingale rose (`rose_type: true` default), proportional pie/donut (`rose_type: false`, `inner_radius`), half-donut (`end_angle`), nested `ring` |
| `radar` | Polygon or circular (`shape: "circle"`) multi-axis radar (`indicators`) |
| `scatter` | Scatter, `bubble`, `regression` fit, `contour` density isolines, `marginal` histograms |
| `candlestick` | Financial candlestick & OHLC (`candlestick_style: "ohlc"`, 4 values per item: open, close, lowest, highest) |
| `table` | Data table with custom spans/styles and inline cell sparklines (`number[]` cells, `sparkline_type`) |
| `heatmap` | Matrix heatmap, stepped color `thresholds`, punch card (`symbol: "circle"`) |
| `funnel` | Conversion funnel chart |
| `waterfall` | Cumulative waterfall chart |
| `calendar` | Calendar contribution heatmap |
| `gauge` | Dial gauge, segmented `thresholds`, `multi_ring` progress (alias: `guage`) |
| `treemap` | Hierarchical area treemap |
| `box_plot` | Statistical five-number summary box plot |
| `sunburst` | Multi-level radial sunburst hierarchy |
| `sankey` | Flow & energy allocation diagram (`orient`: horizontal/vertical) |
| `tree` | Orthogonal (`orient`) and radial (`layout: "radial"`) hierarchy tree |
| `graph` | Force/node-link network graph (`nodes`, `links`) |
| `parallel` | Multi-dimensional parallel coordinates |
| `theme_river` | Stacked stream/theme river over time |
| `histogram` | Distribution frequency bins |
| `polar_bar` | Radial & concentric polar bar chart |
| `chord` | Bidirectional relationship chord ring |
| `gantt` | Task schedule & milestone timeline |
| `map` | Choropleth GeoJSON map (`geo_json` object or registered map name) |
| `lines` | Origin-destination flow lines on a plane or GeoJSON map (`geo_json`, `lines`, `projection`) |
| `bullet` | KPI measure vs target & qualitative `ranges` (`bullets`) |
| `mermaid` | Pure-Rust Mermaid diagram renderer (`source`, `allow_links`) |
| `multi` | Composite multi-chart canvas (`child_charts`, `align_plots`, `gap`; alias: `multi_chart`) |

### Mermaid Diagrams

`type: "mermaid"` renders **13 canonical diagram types** and **7 aliases** directly in Rust without Puppeteer or Chromium:

- **Canonical**: `flowchart`, `sequenceDiagram`, `stateDiagram-v2`, `classDiagram`, `erDiagram`, `mindmap`, `quadrantChart`, `pie`, `gantt`, `sankey-beta`, `xychart-beta`, `radar-beta`, `treemap-beta`
- **Aliases**: `graph` → `flowchart`, `stateDiagram` → `stateDiagram-v2`, `classDiagram-v2` → `classDiagram`, `sankey` → `sankey-beta`, `xychart` → `xychart-beta`, `radar` → `radar-beta`, `treemap` → `treemap-beta`
- **Link policy (`allow_links`)**: Defaults to `true` on HTTP API (permitting `http://`, `https://`, `mailto:`, and relative URLs while blocking `javascript:`/`data:`), and defaults to `false` on MCP `render_mermaid` / `render_chart("mermaid")` for untrusted prompt safety.

```json
{
  "type": "mermaid",
  "theme": "grafana",
  "source": "flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"
}
```

## MCP Server (`/mcp`)

The stateless Streamable HTTP MCP endpoint (`/mcp`) lets AI assistants discover schemas, validate options, and render charts or Mermaid diagrams:

- **Tools (6)**: `list_chart_types`, `get_chart_schema` (`essential` / `full`), `validate_chart`, `render_chart`, `validate_mermaid`, `render_mermaid` (MCP raster output defaults to `png` at `scale: 2`).
- **Resources & Templates (8)**: `charts://themes`, `charts://fonts`, `charts://maps`, `charts://mermaid/capabilities`, `charts://llms.txt`, `charts://llms-full.txt`, `charts://examples/{type}`, `charts://examples/mermaid/{diagram}`.

Connect with Claude Code:

```bash
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

Or `.mcp.json`:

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

Host validation is disabled by default; set `MCP_ALLOWEDHOSTS` (comma-separated, e.g. `charts.example.com`) to reject other `Host` headers with HTTP `403`.

## Short-Link Storage Backends

Short-link storage is pluggable via pure-Rust drivers compiled in by default (`default = ["redis-store", "postgres-store", "mysql-store"]`, customizable with `--no-default-features`).

| Backend | Behavior & Expiration | Selection |
|---|---|---|
| **Memory** | Bounded in-memory LRU/earliest-expiry store with TTL (`SHORTLINK_MAXENTRIES`, `SHORTLINK_DEFAULTTTL`, `SHORTLINK_MAXTTL`). | Default when neither `REDIS_URL` nor `DATABASE_URL` is set, or `SHORTLINK_STORE=memory`. |
| **Redis** | Standalone (`redis://`), `rustls` TLS (`rediss://`), and Redis Cluster (`REDIS_CLUSTER=true`, comma-separated nodes, or `redis+cluster://` / `rediss+cluster://`). Atomic `SET ... NX EX` with TTL. | `REDIS_URL` set (when `DATABASE_URL` is unset), or `SHORTLINK_STORE=redis`. |
| **PostgreSQL / MySQL (SQLx)** | Permanent append-only structured table (`BIGSERIAL` / `BIGINT UNSIGNED AUTO_INCREMENT` surrogate PK + `UNIQUE(short_id)`), ignoring `ttl` (`ttl` and `expires_at` return `null`). | `DATABASE_URL` set (`postgres://`, `postgresql://`, `mysql://`, `mariadb://`), or `SHORTLINK_STORE=database` / `postgres` / `mysql`. |

Startup performs a fail-fast connectivity check (Redis `PING`, SQL `CREATE TABLE IF NOT EXISTS` when `DATABASE_AUTOMIGRATE=true`, or `SELECT 1` when `false`). `/ping` remains a lightweight process liveness probe.

```bash
# Redis standalone / TLS
REDIS_URL=redis://127.0.0.1:6379/0 charts-rs-web

# Redis Cluster
REDIS_URL=redis://node1:6379,redis://node2:6379 REDIS_CLUSTER=true charts-rs-web

# PostgreSQL (permanent short links)
DATABASE_URL=postgres://user:pass@127.0.0.1:5432/charts charts-rs-web

# MySQL (permanent short links)
DATABASE_URL=mysql://user:pass@127.0.0.1:3306/charts charts-rs-web
```

If your production database user has no DDL privileges, set `DATABASE_AUTOMIGRATE=false` and create the table manually:

<details>
<summary>PostgreSQL &amp; MySQL manual DDL</summary>

PostgreSQL:
```sql
CREATE TABLE IF NOT EXISTS chart_short_links (
    id BIGSERIAL PRIMARY KEY,
    short_id VARCHAR(64) NOT NULL UNIQUE,
    format VARCHAR(16) NOT NULL,
    scale REAL NOT NULL,
    options JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
```

MySQL:
```sql
CREATE TABLE IF NOT EXISTS `chart_short_links` (
    `id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
    `short_id` VARCHAR(64) NOT NULL,
    `format` VARCHAR(16) NOT NULL,
    `scale` FLOAT NOT NULL,
    `options` JSON NOT NULL,
    `created_at` DATETIME NOT NULL,
    UNIQUE KEY `uk_short_id` (`short_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
```

</details>

## Configuration & Environment Variables

| Variable | Description | Default |
|---|---|---|
| `RUST_ENV` | Config profile (`dev` / `production`) | `dev` (Docker: `production`) |
| `BASIC_LISTEN` | HTTP bind address | `0.0.0.0:5000` (`dev`: `127.0.0.1:5000`) |
| `BASIC_REQUESTLIMIT` | Request limit setting | `1000` |
| `CHARTS_FONT_PATH` | Comma-separated font directories (`.ttf` / `.otf`) | Empty (Docker: `/usr/share/fonts`) |
| `CHARTS_MAP_PATH` | Comma-separated GeoJSON directories (`.json` / `.geojson`) | Empty (built-in `demo` only) |
| `CHARTS_THEME_<name>` | Register custom JSON theme under `<name>` | None |
| `CHARTS_THREADS` | Tokio worker threads | CPU core count |
| `MCP_ALLOWEDHOSTS` | Allowed `Host` values for `/mcp` (comma-separated; `403` otherwise) | Empty (disabled) |
| `LIMITS_MAXJSONBYTES` | Maximum request JSON payload size in bytes | `1048576` (1 MiB) |
| `LIMITS_MAXCANVASSIDE` | Maximum scaled canvas `width` / `height` in pixels | `8192` |
| `LIMITS_MAXDATAPOINTS` | Maximum total array elements across chart JSON | `100000` |
| `LIMITS_MAXMERMAIDSOURCE` | Maximum Mermaid `source` size in bytes | `65536` (64 KiB) |
| `SHORTLINK_STORE` | `memory`, `redis`, `database`, `postgres`, or `mysql` | Empty (auto-detect) |
| `SHORTLINK_DEFAULTTTL` | Default short-link TTL in seconds (`memory` / `redis`) | `86400` (24h) |
| `SHORTLINK_MAXTTL` | Maximum short-link TTL in seconds (`memory` / `redis`) | `604800` (7d) |
| `SHORTLINK_MAXENTRIES` | Maximum entries for `memory` store | `10000` |
| `SHORTLINK_BASEURL` | Public URL prefix for returned short links (inferred from `Host` if empty) | Empty |
| `REDIS_URL` | Redis URL (`redis://`, `rediss://`, `+cluster://`, or comma-separated nodes) | Empty |
| `REDIS_CLUSTER` | Force Redis Cluster mode | `false` |
| `REDIS_KEYPREFIX` | Key prefix in Redis | `charts:short_link:` |
| `DATABASE_URL` | SQLx connection URL (`postgres://`, `postgresql://`, `mysql://`, `mariadb://`) | Empty |
| `DATABASE_MAXCONNECTIONS` | SQLx pool max connections | `10` |
| `DATABASE_MINCONNECTIONS` | SQLx pool min idle connections | `0` |
| `DATABASE_ACQUIRETIMEOUT` | SQLx connection acquire timeout in seconds | `5` |
| `DATABASE_TABLENAME` | Table name (`[A-Za-z_][A-Za-z0-9_]*`, max 64 chars) | `chart_short_links` |
| `DATABASE_AUTOMIGRATE` | Auto-run `CREATE TABLE IF NOT EXISTS` at startup | `true` |
| `LOG_LEVEL` | Tracing log level | `INFO` |

## Local Development

```bash
# Build embedded Web Playground (requires Node.js + Yarn)
make build-web

# Run tests, clippy, and formatting checks
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check

# Start local server with embedded fonts
CHARTS_FONT_PATH=./fonts cargo run
```

## License

Licensed under the [Apache-2.0 License](./LICENSE).
