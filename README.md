# charts-rs-web

[中文](./README-zh.md) · [Online Playground](https://charts.vicanso.dev/) · [charts-rs](https://github.com/vicanso/charts-rs)

**Pure-Rust chart & diagram rendering server, Web Workbench, and MCP Server** powered by [`charts-rs`](https://github.com/vicanso/charts-rs). Renders **41 chart types** (32 core charts + `multi` composite canvas + 8 pure-Rust diagram DSLs: `mermaid`, `dot`, `c4`, `d2`, `plantuml`, `dbml`, `wavedrom`, `svgbob`), **26 Mermaid diagram types**, and transpiles **10 deterministic engineering source formats** (`sources`) directly to **SVG, PDF, PNG, JPEG, WebP, or AVIF** — with zero headless browser or Node.js runtime dependencies.

[![Apache licensed](https://img.shields.io/badge/license-apache2-blue.svg)](./LICENSE)
[![Docker Image](https://img.shields.io/docker/pulls/vicanso/charts-rs-web.svg)](https://hub.docker.com/r/vicanso/charts-rs-web)
[![Build & Publish](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml/badge.svg?branch=main)](https://github.com/vicanso/charts-rs-web/actions/workflows/publish.yml)

<p align="center">
  <img src="./images/gallery.png" alt="charts-rs-web gallery showcasing charts and Mermaid diagrams">
</p>

<p align="center">
  <img src="./images/workbench-mermaid.png" alt="charts-rs-web workbench editing and previewing a Mermaid diagram">
</p>

## Highlights

- **Zero browser runtime**: Pure-Rust SVG generation, vector PDF export (`application/pdf`), and raster encoding (`SVG`, `PDF`, `PNG`, `JPEG`, `WebP`, `AVIF`) with `scale` (`1`–`4`) and quality controls.
- **41 chart types + 8 diagram DSLs + 10 source transpilers**: Covers bar/lollipop/dumbbell, line/slope, pie, scatter, candlestick, violin/box/ridgeline plot, heatmap, radar, stat, timeline, bullet, word cloud, venn, sankey, chord, treemap, sunburst/icicle/flame graph, gantt, GeoJSON map/bubble/flows, inline-sparkline tables, `MultiChart` grid/composites, sketch mode, adaptive `dark_theme`, `text_as_paths`, SVG `animation`, 26 canonical Mermaid engines (including Mermaid C4, `journey`, and `requirementDiagram`), Graphviz DOT (`digraph`/`graph`), C4 (Structurizr/Mermaid/PlantUML), D2, DBML, PlantUML, WaveDrom, svgbob, plus deterministic transpilers for SQL DDL, OpenAPI, JSON Schema, GraphQL SDL, Protobuf, Markdown, JSON, Cargo, Go, and npm lockfiles.
- **Interactive Web Workbench & Gallery**: Embedded React + Monaco workspace with 129 curated examples (73 chart variants + 29 Mermaid + 17 diagram DSLs + 10 source formats), dual source & `JSON` editor modes across all 8 diagram DSLs and 10 source formats, a one-click source-format importer/transpiler, a **Workflow** export modal (Pro Key in `localStorage`, cURL, Dify/Coze OpenAPI, n8n JSON, Feishu/WeCom cards), light/dark sync, and short-link sharing (`/s/{id}` and `/?s={id}`).
- **Deterministic Normalization, Multi-Chart Reports & Templates**: Automatic CJK font fallback (`Noto Sans SC` / `CHARTS_DEFAULTCJKFONT`) and deterministic ingress repair (`repair=true` by default, strict `POST /api/charts/validate` preserved), stateless multi-chart Markdown report rendering (`POST /api/reports/render` -> multi-page A4 vector PDF or tall PNG/SVG card), and reusable preset templates (`GET /api/presets`, `POST /api/templates/render`).
- **Stateless MCP Server (`/mcp`), OpenAPI (`/openapi.json`) & LLM Docs (`/llms.txt`, `/llms-full.txt`)**: Streamable HTTP MCP with optional Pro Key auth (`Authorization: Bearer`, `X-Pro-Key`, `/mcp?key=`), 9 tools (`list_chart_types`, `get_chart_schema`, `validate_chart`, `render_chart`, `validate_diagram`, `render_diagram`, `render_report`, `render_template`, `convert_source`, including `output: "short_link"`), 11 `charts://` resources/templates, and an OpenAPI 3.1.0 schema at `/openapi.json` ready for Dify, Coze, FastGPT, and GPT Actions.
- **Open-Source Core + Indie Pro Tier**: Free unauthenticated renders carry a subtle corner `vicanso` vector badge and 24h short-link TTL cap; self-hosted or commercial **Pro Keys** (`Authorization: Bearer`, `X-Pro-Key`, `?key=`) omit watermarks or apply stateless white-label `watermark_text` / report `footer_text` branding (also unlocked without a key on `--no-watermark` instances), upsert fixed `/s/{id}` short links in place (`PUT /api/charts/short-links/{id}` / `short_link_id`), mint stateless HMAC **Signed URLs** (`POST /api/charts/signed-url`), extend short links up to 90d across **Memory**, **Redis**, and **PostgreSQL / MySQL** (via pure-Rust **SQLx** with automatic expiration cleanup), and raise rate/payload limits.

## Quick Start

Run with Docker (bundles `Noto Sans SC` CJK fonts and prebuilt web assets):

```bash
docker run -d --restart=always \
  -p 5000:5000 \
  --name charts-rs-web \
  vicanso/charts-rs-web
```

Open `http://127.0.0.1:5000` for the Web Workbench & Gallery, call the HTTP API, or connect over MCP:

```bash
# Render a 2x HiDPI PNG bar chart
curl -sX POST 'http://127.0.0.1:5000/api/charts/png?scale=2' \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.png

# Render a vector PDF bar chart
curl -sX POST http://127.0.0.1:5000/api/charts/pdf \
  -H 'Content-Type: application/json' \
  -d '{"type":"bar","theme":"grafana","x_axis_data":["Mon","Tue","Wed"],"series_list":[{"name":"Visits","data":[120,185,154]}]}' \
  -o chart.pdf

# Render a Mermaid flowchart to SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B{Gateway}\n  B -->|OK| C[(Database)]"}' \
  -o flow.svg

# Render a D2 architecture diagram to SVG
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"d2","source":"direction: right\nweb -> api: HTTPS\napi -> db: SQL"}' \
  -o arch.svg

# Render `go mod graph` dependencies directly via `/api/charts/svg` (all 10 source formats also support `/api/charts/*` and `/api/charts/short-links`)
curl -sX POST http://127.0.0.1:5000/api/charts/svg \
  -H 'Content-Type: application/json' \
  -d '{"type":"go_mod_graph","source":"example.com/app github.com/gin-gonic/gin@v1.10.0"}' \
  -o gomod.svg

# Transpile SQL DDL directly into a Mermaid ER diagram SVG
curl -sX POST 'http://127.0.0.1:5000/api/sources/convert?format=sql_ddl&render=svg' \
  --data-binary 'CREATE TABLE users (id INT PRIMARY KEY); CREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));' \
  -o er.svg

# Connect Claude Code over MCP
claude mcp add --transport http charts http://127.0.0.1:5000/mcp
```

## Documentation

| | |
|---|---|
| [HTTP & MCP API](./docs/api.md) | Endpoints, rendering parameters, Mermaid capabilities, validation errors, and `/mcp` setup |
| [Deployment & Storage](./docs/deployment.md) | Memory / Redis / SQLx (PostgreSQL & MySQL) short-link backends, manual DDL, fonts, maps, and env vars |
| [Chart & Diagram DSL Gallery](https://github.com/vicanso/charts-rs/blob/main/docs/gallery.md) | Visual catalog of all chart types, variants, and diagram DSLs |
| [JSON Options Reference](https://github.com/vicanso/charts-rs/blob/main/docs/json.md) | Complete per-field JSON options reference (or fetch `GET /llms-full.txt` from a running server) |

## License

Licensed under the [Apache-2.0 License](./LICENSE).
